//! PS5: seven exact finite remaining processing cells, public Session only.
use super::*;
use lasercraft::{
    model::{Document, Shape},
    raster::EngraveSettings,
};
use std::{
    fs::{self, File},
    io::Write,
};

struct Receipts {
    file: File,
    refusals: usize,
    recoveries: usize,
}
impl Receipts {
    fn new(f: &Fixture) -> Self {
        let root = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
            })
            .join("processing-seven-cells")
            .join(format!("{:032x}", rand::random::<u128>()));
        fs::create_dir_all(&root).unwrap();
        eprintln!("Processing seven-cell evidence: {}", root.display());
        let mut r = Self {
            file: File::create(root.join("receipts.jsonl")).unwrap(),
            refusals: 0,
            recoveries: 0,
        };
        r.write(json!({"kind":"source","source_sha256":format!("{:x}",sha2::Sha256::digest(include_bytes!("seven_cells.rs"))),"ids":{"a":f.a,"b":f.b,"c":f.c,"sentinel":f.sentinel,"bitmap":f.bitmap},"fixture":f.h.editor_snapshot(),"clipboard":f.clipboard(),"limits":"Direct publicSession only; no adapters, worker, native or arbitraryprofiledefaults proof."}));
        r
    }
    fn write(&mut self, v: Value) {
        writeln!(self.file, "{v}").unwrap();
        self.file.flush().unwrap();
    }
    fn refuse(&mut self, f: &Fixture, label: &str, request: LiveRequest, code: &str) {
        let editor = f.h.editor_snapshot();
        let buffer = f.clipboard();
        let assets = assets(&editor.0);
        let reply = f.h.request(request.clone());
        assert!(!reply.ok, "{label}: {reply:?}");
        assert_eq!(reply.code.as_deref(), Some(code), "{reply:?}");
        assert_eq!(f.h.editor_snapshot(), editor);
        assert_eq!(f.clipboard(), buffer);
        assert_eq!(self::assets(&f.h.document()), assets);
        self.refusals += 1;
        self.write(json!({"kind":"refusal","label":label,"request":request,"reply":reply,"actual_before":editor,"actual_after":f.h.editor_snapshot(),"clipboard_before":buffer,"clipboard_after":f.clipboard(),"asset_hashes":asset_hashes(&assets)}));
    }
    fn edit(&mut self, f: &Fixture, label: &str, route: &str, args: Value, expected: Document) {
        let before = f.h.editor_snapshot();
        let buffer = f.clipboard();
        let assets = assets(&before.0);
        let request = f.req(route, args);
        let reply = f.h.request(request.clone());
        assert!(reply.ok, "{reply:?}");
        assert_eq!(reply.result.as_ref().unwrap()["changed"], true, "{reply:?}");
        let after = f.h.editor_snapshot();
        assert_eq!(after.0, expected);
        assert_eq!(after.1, before.1);
        assert_eq!(after.2.revision, before.2.revision + 1);
        assert_eq!(after.2.document_id, before.2.document_id);
        assert!(after.2.can_undo && !after.2.can_redo);
        assert_eq!(f.clipboard(), buffer);
        assert_eq!(self::assets(&after.0), assets);
        assert!(f.h.undo());
        let undone = f.h.document();
        assert_eq!(undone, before.0);
        assert!(f.h.redo());
        let redone = f.h.document();
        assert_eq!(redone, expected);
        assert_eq!(self::assets(&redone), assets);
        self.recoveries += 1;
        self.write(json!({"kind":"edit_recovery","label":label,"request":request,"reply":reply,"before":before,"actual_after":after,"expected_document":expected,"actual_undo":undone,"actual_redo":redone,"clipboard":buffer,"asset_hashes":asset_hashes(&assets)}));
        // Status alone cannot prove clipboard payload survived: paste the original
        // 11/21/passes2/Score/outputOff buffer onto sentinel, then actual Undo.
        f.buffer_effect();
        self.write(json!({"kind":"clipboard_effect","label":label,"literal_score":{"power_percent":11.,"speed_mm_s":21.,"passes":2},"active_operation":"score","output_enabled":false,"document_restored":f.h.document()}));
        assert_eq!(f.h.document(), redone);
    }
}
use sha2::Digest;
fn assets(d: &Document) -> Vec<(u64, Vec<u8>, Vec<u8>)> {
    d.shapes
        .iter()
        .filter_map(|s| {
            if let Shape::Bitmap { id, asset, .. } = s {
                Some((
                    *id,
                    asset.asset().unwrap().png_bytes().to_vec(),
                    asset.asset().unwrap().rgba_bytes().to_vec(),
                ))
            } else {
                None
            }
        })
        .collect()
}
fn asset_hashes(a: &[(u64, Vec<u8>, Vec<u8>)]) -> Vec<Value> {
    a.iter().map(|(id,png,rgba)|json!({"id":id,"png":format!("{:x}",sha2::Sha256::digest(png)),"rgba":format!("{:x}",sha2::Sha256::digest(rgba))})).collect()
}
fn operation(d: &Document, ids: &[u64], op: VectorOperation) -> Document {
    let mut expected = d.clone();
    for a in &mut expected.processing_settings {
        if ids.contains(&a.shape_id) {
            a.active_operation = op;
        }
    }
    expected
}
fn assert_output(v: &Value) {
    assert_eq!(
        v,
        &json!({"state":"mixed","leaf_count":2,"enabled_count":1})
    );
}

#[test]
fn seven_remaining_processing_cells_refuse_atomically_then_current_same_route_recovers() {
    let f = Fixture::new();
    let mut r = Receipts::new(&f);
    f.select(vec![shape(f.a)]);
    // Single-vector invalid target and invalid enum are distinct activations.
    for (label, args, code, op) in [
        (
            "single-vector-missing-target",
            json!({"shape_id":u64::MAX,"operation":"fill","expected_selection_epoch":f.epoch()}),
            "validation_error",
            VectorOperation::Fill,
        ),
        (
            "single-vector-invalid-operation",
            json!({"shape_id":f.a,"operation":"engrave","expected_selection_epoch":f.epoch()}),
            "invalid_arguments",
            VectorOperation::Cut,
        ),
    ] {
        // Selection epoch may advance through real Undo/Redo and clipboard proof.
        let mut args = args;
        args["expected_selection_epoch"] = json!(f.epoch());
        r.refuse(&f, label, f.req("set_vector_operation", args), code);
        let expected = operation(&f.h.document(), &[f.a], op);
        r.edit(
            &f,
            label,
            "set_vector_operation",
            json!({"shape_id":f.a,"operation":op,"expected_selection_epoch":f.epoch()}),
            expected,
        );
    }
    let old = f.req(
        "set_vector_operation",
        json!({"shape_id":f.a,"operation":"score","expected_selection_epoch":f.epoch()}),
    );
    let old_revision = old.expected_revision.unwrap();
    f.ok("rename_object",json!({"target":shape(f.sentinel),"name":"Public source change retires single-vector revision"}));
    assert_eq!(f.h.metadata().revision, old_revision + 1);
    r.refuse(&f, "single-vector-old-source", old, "stale_revision");
    let expected = operation(&f.h.document(), &[f.a], VectorOperation::Score);
    r.edit(
        &f,
        "single-vector-old-source",
        "set_vector_operation",
        json!({"shape_id":f.a,"operation":"score","expected_selection_epoch":f.epoch()}),
        expected,
    );

    f.select(vec![shape(f.a), shape(f.b)]);
    r.refuse(&f,"target-vector-missing-member",f.req("set_targets_vector_operation",json!({"targets":[shape(f.a),shape(u64::MAX)],"operation":"fill","expected_selection_epoch":f.epoch()})),"validation_error");
    let expected = operation(&f.h.document(), &[f.a, f.b], VectorOperation::Fill);
    r.edit(&f,"target-vector-missing-member","set_targets_vector_operation",json!({"targets":[shape(f.a),shape(f.b)],"operation":"fill","expected_selection_epoch":f.epoch()}),expected);

    // Invalid target cannot partially hide a real member; corrected hide is one undoable edit.
    r.refuse(
        &f,
        "visibility-missing-member",
        f.req(
            "set_object_state",
            json!({"targets":[shape(f.a),shape(u64::MAX)],"hidden":true}),
        ),
        "validation_error",
    );
    let mut expected = f.h.document();
    expected.set_object_state(&[f.a, f.b], Some(true), None);
    r.edit(
        &f,
        "visibility-missing-member",
        "set_object_state",
        json!({"targets":[shape(f.a),shape(f.b)],"hidden":true}),
        expected,
    );

    f.select(vec![shape(f.bitmap[0])]);
    let old_epoch = f.epoch();
    let old=f.req("set_engrave_settings",json!({"targets":[shape(f.bitmap[0])],"expected_selection_epoch":old_epoch,"settings":{"power_percent":27.,"speed_mm_s":97.,"passes":4,"density_lines_cm":60}}));
    let old_revision = old.expected_revision;
    f.select(vec![shape(f.sentinel)]);
    f.select(vec![shape(f.bitmap[0])]);
    assert!(f.epoch() > old_epoch);
    assert_eq!(
        Some(f.h.metadata().revision),
        old_revision,
        "isolate selection from document CAS"
    );
    r.refuse(&f, "engrave-old-selection", old, "selection_changed");
    let mut expected = f.h.document();
    let Shape::Bitmap { engrave, .. } = expected
        .shapes
        .iter_mut()
        .find(|s| s.id() == f.bitmap[0])
        .unwrap()
    else {
        unreachable!()
    };
    *engrave = EngraveSettings {
        power_percent: 27.,
        speed_mm_s: 97.,
        passes: 4,
        density_lines_cm: 60,
        ..Default::default()
    };
    r.write(json!({"kind":"selection_authority","old_epoch":old_epoch,"current_epoch":f.epoch(),"document_revision_unchanged":old_revision}));
    r.edit(&f,"engrave-old-selection","set_engrave_settings",json!({"targets":[shape(f.bitmap[0])],"expected_selection_epoch":f.epoch(),"settings":{"power_percent":27.,"speed_mm_s":97.,"passes":4,"density_lines_cm":60}}),expected);

    let scope = json!({"canvas":"primary","target":"project_primary","mode":"laser_plane"});
    r.refuse(
        &f,
        "output-query-missing-target",
        f.req(
            "targets_output_state",
            json!({"scope":scope,"targets":[shape(u64::MAX)]}),
        ),
        "validation_error",
    );
    let before = f.h.editor_snapshot();
    let buffer = f.clipboard();
    let request = f.req(
        "targets_output_state",
        json!({"scope":scope,"targets":[shape(f.a),shape(f.b)]}),
    );
    let reply = f.h.request(request.clone());
    assert!(reply.ok, "{reply:?}");
    let value = reply.result.as_ref().unwrap();
    assert_output(value);
    assert_eq!(f.h.editor_snapshot(), before);
    assert_eq!(f.clipboard(), buffer);
    // Executed bad actual-value fixture must be rejected by the same literal oracle.
    let mut wrong = value.clone();
    wrong["enabled_count"] = json!(2);
    assert!(std::panic::catch_unwind(|| assert_output(&wrong)).is_err());
    r.recoveries += 1;
    r.write(json!({"kind":"query_recovery","label":"output-query-missing-target","request":request,"reply":reply,"actual_before":before,"actual_after":f.h.editor_snapshot(),"clipboard":buffer,"wrong_enabled_count_rejected":true}));
    f.buffer_effect();
    assert_eq!(f.h.document(), before.0);
    r.write(json!({"kind":"clipboard_effect","label":"output-query-missing-target","document_restored":f.h.document()}));
    assert_eq!((r.refusals, r.recoveries), (7, 7));
    f._owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    r.write(json!({"kind":"complete","refusals":r.refusals,"same_route_recoveries":r.recoveries,"actual_document_undo_redo_pairs":5,"view_only_recoveries":1,"literal_output_query_recoveries":1,"clipboard_effect_proofs":7,"owners_drained":true}));
}
