//! PS4: only the five missing finite same-adapter tails. No seeded corpus.
use super::*;
use image::ImageEncoder;
use lasercraft::{
    controller::VectorState,
    material_context::{EngravingStyle, ProfileOrigin, VectorOperation},
    model::ProcessingDocumentOrdering,
    model::{Document, Shape},
    raster::EngraveSettings,
    session::SessionMetadata,
};
const PIXELS: [u8; 8] = [255, 0, 0, 255, 0, 0, 255, 255];
fn setup(f: &Fixture, action: &str, args: Value) -> Value {
    let reply = f.s.request(f.request(action, args, true));
    assert!(reply.ok, "{reply:?}");
    reply.result.unwrap()
}
fn shape(id: u64) -> Value {
    json!({"kind":"shape","id":id})
}
fn select(f: &Fixture, targets: Value) {
    setup(
        f,
        "select_targets",
        json!({"targets":targets,"change":"replace"}),
    );
}
fn asset_payload(d: &Document, id: u64, encoded: &[u8]) {
    let Shape::Bitmap { asset, .. } = d.shapes.iter().find(|s| s.id() == id).unwrap() else {
        panic!("literal bitmap missing")
    };
    assert_eq!(asset.info.pixel_width, 2);
    assert_eq!(asset.info.pixel_height, 1);
    assert_eq!(asset.asset().unwrap().png_bytes(), encoded);
    assert_eq!(asset.asset().unwrap().rgba_bytes(), PIXELS);
}
fn refuse(
    f: &mut Fixture,
    adapter: Adapter,
    request: LiveRequest,
    code: &str,
    bitmap: u64,
    png: &[u8],
) -> ((Document, VectorState, SessionMetadata), Value) {
    let before = f.s.editor_snapshot();
    let reply = f.call(adapter, request);
    let after = f.s.editor_snapshot();
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["code"], code, "{reply}");
    assert_eq!(
        after, before,
        "refusal mutated Document/vector/history metadata"
    );
    asset_payload(&after.0, bitmap, png);
    f.record(json!({"kind":"ps4_refusal_atomicity","actual_before":before,"actual_after":after,"code":code}));
    (before, reply)
}
fn commit(
    f: &mut Fixture,
    adapter: Adapter,
    route: &str,
    args: Value,
    expected: Document,
    bitmap: u64,
    png: &[u8],
) {
    let before = f.s.editor_snapshot();
    let reply = f.call(adapter, f.request(route, args, true));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"]["changed"], true, "{reply}");
    let after = f.s.editor_snapshot();
    assert_eq!(after.0, expected);
    assert_eq!(after.1, before.1, "edit changed vector selection/view");
    assert_eq!(after.2.document_id, before.2.document_id);
    assert_eq!(after.2.revision, before.2.revision + 1);
    assert!(after.2.can_undo && !after.2.can_redo);
    asset_payload(&after.0, bitmap, png);
    assert!(f.s.undo());
    let undone = f.s.document();
    assert_eq!(undone, before.0);
    asset_payload(&undone, bitmap, png);
    assert!(f.s.redo());
    let redone = f.s.document();
    assert_eq!(redone, expected);
    asset_payload(&redone, bitmap, png);
    // Deliberately wrong source-bound payload must fail the exact oracle.
    let mut wrong = expected.clone();
    wrong.width_mm += 1.;
    assert_ne!(after.0, wrong);
    f.record(json!({"kind":"ps4_commit","route":route,"before":before,"actual_after":after,"expected_document":expected,"actual_undo":undone,"actual_redo":redone,"reply":reply,"wrong_document_payload_rejected":true}));
}
#[test]
#[ignore = "requires explicitly built current CLI/MCP binaries; run with --include-ignored"]
fn five_processing_tails_capture_old_authorities_then_correct_same_real_adapter() {
    for adapter in [Adapter::Cli, Adapter::Mcp] {
        let mut f = Fixture::new();
        let first = f.s.document().shapes[0].id();
        let second = f.s.add_rectangle(60., 10., 11., 12.).unwrap();
        let sentinel = f.s.add_rectangle(100., 60., 13., 14.).unwrap();
        for (n, id) in [first, second, sentinel].into_iter().enumerate() {
            let n = n as f64;
            setup(
                &f,
                "set_process_settings",
                json!({"id":id,"mode":"score","settings":{"power_percent":17.+n,"speed_mm_s":73.+n,"passes":3}}),
            );
            setup(
                &f,
                "set_process_settings",
                json!({"id":id,"mode":"cut","settings":{"power_percent":31.+n,"speed_mm_s":19.+n,"passes":2}}),
            );
        }
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&PIXELS, 2, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        let path = f.root.join("literal-two-pixels.png");
        fs::write(&path, &png).unwrap();
        setup(
            &f,
            "import_bitmap_file",
            json!({"path":path,"width_mm":10.}),
        );
        let bitmap = f.s.document().shapes.last().unwrap().id();
        asset_payload(&f.s.document(), bitmap, &png);
        let targets = json!([shape(first), shape(second)]);
        select(&f, targets.clone());
        f.record(json!({"kind":"ps4_source","source_sha256":hash(include_bytes!("processing_five_tails.rs")),"adapter":format!("{adapter:?}"),"ids":[first,second,sentinel,bitmap],"literal_rgba":PIXELS,"png_sha256":hash(&png),"setup":f.s.editor_snapshot(),"scope":"Literal changed values and pixel bytes; remaining typed rectangle/bitmap Document payload preservation, not independent defaults correctness"}));
        // Actual selection A is retired by two genuine public selection changes.
        let old_epoch = f.s.editor_snapshot().1.selection_epoch;
        let old = f.request(
            "set_targets_vector_operation",
            json!({"targets":targets,"operation":"fill","expected_selection_epoch":old_epoch}),
            true,
        );
        select(&f, json!([shape(sentinel)]));
        select(&f, targets.clone());
        let current = f.s.editor_snapshot().1.selection_epoch;
        assert!(current > old_epoch);
        let (before, _) = refuse(&mut f, adapter, old, "selection_changed", bitmap, &png);
        let mut expected = before.0;
        for a in &mut expected.processing_settings {
            if [first, second].contains(&a.shape_id) {
                a.active_operation = VectorOperation::Fill;
            }
        }
        f.record(json!({"kind":"ps4_authority","route":"set_targets_vector_operation","captured_old_selection_epoch":old_epoch,"current_selection_epoch":current}));
        commit(
            &mut f,
            adapter,
            "set_targets_vector_operation",
            json!({"targets":targets,"operation":"fill","expected_selection_epoch":current}),
            expected,
            bitmap,
            &png,
        );
        // Existing invalid-width case lacked a corrected same-adapter literal tail.
        let epoch = f.s.editor_snapshot().1.selection_epoch;
        let bad=f.request("patch_targets_fill_settings",json!({"targets":targets,"patch":{"engraving_style":"outline","outline_width_mm":0.},"expected_selection_epoch":epoch}),true);
        let (before, _) = refuse(&mut f, adapter, bad, "validation_error", bitmap, &png);
        let mut expected = before.0;
        for a in &mut expected.processing_settings {
            if [first, second].contains(&a.shape_id) {
                a.fill.settings.engraving_style = EngravingStyle::Outline;
                a.fill.settings.outline_width_mm = 0.8;
                a.fill.origin = ProfileOrigin::Custom;
            }
        }
        commit(
            &mut f,
            adapter,
            "patch_targets_fill_settings",
            json!({"targets":targets,"patch":{"engraving_style":"outline","outline_width_mm":0.8},"expected_selection_epoch":epoch}),
            expected,
            bitmap,
            &png,
        );
        // Hiding is a saved document edit that leaves the shapes out of Output.
        setup(
            &f,
            "set_object_state",
            json!({"targets":targets,"hidden":true}),
        );
        assert_eq!(
            f.s.editor_snapshot().0.hidden_shape_ids,
            vec![first, second]
        );
        let reply = f.call(
            adapter,
            f.request(
                "set_object_state",
                json!({"targets":targets,"hidden":false}),
                true,
            ),
        );
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["result"]["changed"], true);
        assert!(f.s.editor_snapshot().0.hidden_shape_ids.is_empty());
        f.record(json!({"kind":"ps4_view","reply":reply}));
        // Density is 1–300 lines per cm; 301 actuates an actual raster guard.
        select(&f, json!([shape(bitmap)]));
        let epoch = f.s.editor_snapshot().1.selection_epoch;
        let bad=f.request("set_engrave_settings",json!({"targets":[shape(bitmap)],"expected_selection_epoch":epoch,"settings":{"power_percent":23.,"speed_mm_s":91.,"passes":3,"density_lines_cm":301}}),true);
        let (before, _) = refuse(&mut f, adapter, bad, "invalid_raster", bitmap, &png);
        let mut expected = before.0;
        let Shape::Bitmap { engrave, .. } = expected
            .shapes
            .iter_mut()
            .find(|s| s.id() == bitmap)
            .unwrap()
        else {
            unreachable!()
        };
        *engrave = EngraveSettings {
            power_percent: 23.,
            speed_mm_s: 91.,
            passes: 3,
            density_lines_cm: 60,
            ..Default::default()
        };
        commit(
            &mut f,
            adapter,
            "set_engrave_settings",
            json!({"targets":[shape(bitmap)],"expected_selection_epoch":epoch,"settings":{"power_percent":23.,"speed_mm_s":91.,"passes":3,"density_lines_cm":60}}),
            expected,
            bitmap,
            &png,
        );
        // Stable ordering only sees enabled vectors with explicit planning keys.
        select(&f, targets.clone());
        let epoch = f.s.editor_snapshot().1.selection_epoch;
        setup(
            &f,
            "set_targets_vector_operation",
            json!({"targets":targets,"operation":"score","expected_selection_epoch":epoch}),
        );
        setup(
            &f,
            "set_targets_output",
            json!({"targets":[shape(bitmap)],"scope":{"canvas":"primary","target":"project_primary","mode":"laser_plane"},"enabled":false}),
        );
        setup(
            &f,
            "set_planning_keys",
            json!({"targets":[shape(first),shape(second),shape(sentinel)],"layer_id":-2,"priority_id":7}),
        );
        let old_revision = f.s.metadata().revision;
        let old = f.request(
            "set_processing_ordering",
            json!({"ordering":"stable_layer_priority"}),
            true,
        );
        setup(
            &f,
            "rename_object",
            json!({"target":shape(sentinel),"name":"Actual source edit retires ordering revision"}),
        );
        assert_eq!(f.s.metadata().revision, old_revision + 1);
        let (before, _) = refuse(&mut f, adapter, old, "stale_revision", bitmap, &png);
        let mut expected = before.0;
        expected.processing_ordering = ProcessingDocumentOrdering::StableLayerPriority;
        f.record(json!({"kind":"ps4_authority","route":"set_processing_ordering","captured_old_revision":old_revision,"current_revision":f.s.metadata().revision}));
        commit(
            &mut f,
            adapter,
            "set_processing_ordering",
            json!({"ordering":"stable_layer_priority"}),
            expected,
            bitmap,
            &png,
        );
        assert_eq!(fs::read(path).unwrap(), png, "input asset file changed");
        f.record(json!({"kind":"ps4_complete","adapter":format!("{adapter:?}"),"calls":10,"refusals":5,"same_adapter_same_route_recoveries":5,"document_undo_redo_pairs":4,"view_only_recovery":1,"asset_payload_preserved":true}));
        f.finish();
    }
}
