//! Rectangle editing/history sequences with an independent numeric ledger.
//! This is a bounded document slice, not all geometry, persistence or UI coverage.
use lasercraft::{
    composition::SelectionTarget,
    model::{Document, Shape},
    session::{LiveRequest, NetworkServices, SessionDependencies, SessionHandle},
    text::FontRegistry,
};
use rand::{Rng, SeedableRng, rngs::StdRng};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Write,
    path::PathBuf,
    sync::Arc,
};

type Ledger = BTreeMap<u64, [f64; 4]>;

fn session(fonts: &Arc<FontRegistry>) -> lasercraft::session::SessionOwner {
    lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
        device: lasercraft::device::DeviceOwner::new(None),
        fonts: Arc::clone(fonts),
        network_services: NetworkServices::Disabled,
    })
    .unwrap()
}

fn check(handle: &SessionHandle, expected: &Ledger) {
    let document = handle.document();
    check_document(&document, expected);
}

fn check_document(document: &Document, expected: &Ledger) {
    assert_eq!(document.shapes.len(), expected.len());
    assert!(document.groups.is_empty());
    let mut seen = BTreeSet::new();
    for shape in &document.shapes {
        match shape {
            Shape::Rectangle {
                id,
                x,
                y,
                width,
                height,
                ..
            } => {
                assert!(seen.insert(*id), "duplicate actual shape identity");
                assert_eq!(expected.get(id), Some(&[*x, *y, *width, *height]));
            }
            unexpected => panic!("unexpected shape: {unexpected:?}"),
        }
    }
    assert_eq!(seen, expected.keys().copied().collect());
}

fn fonts() -> Arc<FontRegistry> {
    FontRegistry::bundled()
}

#[test]
fn rectangle_oracle_rejects_duplicated_identity_and_missing_expected_shape() {
    let handle_owner = session(&fonts());
    let handle = handle_owner.client();
    let a = handle.add_rectangle(10., 20., 30., 40.).unwrap();
    let b = handle.add_rectangle(50., 60., 7., 8.).unwrap();
    let expected = Ledger::from([(a, [10., 20., 30., 40.]), (b, [50., 60., 7., 8.])]);
    let mut actual = handle.document();
    check_document(&actual, &expected);
    actual.shapes[1] = actual.shapes[0].clone();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            check_document(&actual, &expected)
        }))
        .is_err(),
        "oracle accepted duplicated ID hiding a missing shape"
    );
    handle_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}

#[cfg(target_os = "linux")]
fn resources() -> Value {
    json!({
        "fds":fs::read_dir("/proc/self/fd").unwrap().count(),
        "threads":fs::read_dir("/proc/self/task").unwrap().count(),
        "memory":fs::read_to_string("/proc/self/status").unwrap().lines()
            .filter(|line| line.starts_with("VmRSS:") || line.starts_with("VmHWM:"))
            .collect::<Vec<_>>(),
        "scope":"shared test process observation, not an isolated per-session allocation counter"
    })
}
#[cfg(not(target_os = "linux"))]
fn resources() -> Value {
    json!({"unavailable": "process counters need Linux /proc"})
}

#[test]
fn seeded_rectangle_history_and_persistence_sequences() {
    let seeds: u64 = std::env::var("LASERCRAFT_DOCUMENT_SEQUENCE_SEEDS")
        .map(|value| value.parse().expect("seed count"))
        .unwrap_or(1);
    assert!((1..=100).contains(&seeds));
    let fonts = fonts();
    let root = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("document-sequences")
        .join(format!("batch-{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("manifest.json"), serde_json::to_vec_pretty(&json!({
        "seeds":seeds,"operations_per_seed":100,
        "source_sha256":format!("{:x}",Sha256::digest(include_bytes!("document_sequences.rs"))),
        "lock_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../Cargo.lock"))),
        "scope":"single-sheet axis-aligned rectangle edits/history and fresh-session file roundtrip"
    })).unwrap()).unwrap();
    eprintln!("Document sequence batch: {}", root.display());
    for seed in 0..seeds {
        let directory = root.join(format!("seed-{seed:03}-{:016x}", rand::random::<u64>()));
        fs::create_dir_all(&directory).unwrap();
        eprintln!("Document sequence {seed}: {}", directory.display());
        let mut trace = File::create(directory.join("sequence.jsonl")).unwrap();
        writeln!(trace, "{}", json!({"seed":seed,"operations":100,"before":resources(),
            "generator":"StdRng with frozen Cargo.lock; first nine operation classes forced",
            "oracle":"independent rectangle coordinates and history ledger; opaque returned IDs",
            "limits":"single sheet, axis-aligned rectangles, no crash durability or native adapters"})).unwrap();
        let handle_owner = session(&fonts);
        let handle = handle_owner.client();
        let mut rng = StdRng::seed_from_u64(seed);
        let mut history = vec![Ledger::new()];
        let mut cursor = 0usize;
        for step in 0..100 {
            let mut kind = if step < 9 {
                step
            } else {
                rng.random_range(0..9)
            };
            if history[cursor].is_empty() && matches!(kind, 1..=3) {
                kind = 0;
            }
            let mut next = history[cursor].clone();
            let metadata = handle.metadata();
            let mut input = json!({});
            writeln!(
                trace,
                "{}",
                json!({"seed":seed,"step":step,"kind":kind,
                "phase":"before","expected":next,"history_cursor":cursor})
            )
            .unwrap();
            trace.flush().unwrap();
            match kind {
                0 => {
                    let rect = [
                        rng.random_range(20..100) as f64,
                        rng.random_range(20..100) as f64,
                        rng.random_range(1..30) as f64,
                        rng.random_range(1..30) as f64,
                    ];
                    let id = handle
                        .add_rectangle(rect[0], rect[1], rect[2], rect[3])
                        .unwrap();
                    assert!(next.insert(id, rect).is_none());
                    input = json!({"id":id,"rectangle":rect});
                }
                1 => {
                    let id = *next.keys().nth(rng.random_range(0..next.len())).unwrap();
                    let delta = [
                        rng.random_range(1..9) as f64,
                        -(rng.random_range(1..9) as f64),
                    ];
                    assert!(
                        handle
                            .translate_target(
                                SelectionTarget::Shape { id },
                                delta[0],
                                delta[1],
                                None
                            )
                            .unwrap()
                    );
                    let rect = next.get_mut(&id).unwrap();
                    rect[0] += delta[0];
                    rect[1] += delta[1];
                    input = json!({"id":id,"delta":delta});
                }
                2 => {
                    let id = *next.keys().nth(rng.random_range(0..next.len())).unwrap();
                    let rect = next.get_mut(&id).unwrap();
                    rect[2] += 1.;
                    rect[3] += 2.;
                    handle
                        .set_bounds(id, rect[0], rect[1], rect[2], rect[3])
                        .unwrap();
                    input = json!({"id":id,"rectangle":rect});
                }
                3 => {
                    let id = *next.keys().nth(rng.random_range(0..next.len())).unwrap();
                    handle.delete(id).unwrap();
                    next.remove(&id);
                    input = json!({"id":id});
                }
                4 => {
                    assert_eq!(handle.undo(), cursor > 0);
                    cursor = cursor.saturating_sub(1);
                }
                5 => {
                    let changed = cursor + 1 < history.len();
                    assert_eq!(handle.redo(), changed);
                    if changed {
                        cursor += 1;
                    }
                }
                6 => {
                    assert!(handle.add_rectangle(10., 20., -1., 5.).is_err());
                    assert_eq!(
                        serde_json::to_value(handle.metadata()).unwrap(),
                        serde_json::to_value(&metadata).unwrap()
                    );
                    input = json!({"rectangle":[10,20,-1,5],"expected":"refusal"});
                }
                7 => {
                    assert!(metadata.revision > 0);
                    let result = handle.request(LiveRequest {
                        action: "add_rectangle".into(),
                        arguments: json!({"x":1,"y":2,"width":3,"height":4}),
                        expected_document_id: Some(metadata.document_id.clone()),
                        expected_revision: Some(metadata.revision - 1),
                        discard_document_id: None,
                    });
                    assert!(!result.ok);
                    assert_eq!(result.code.as_deref(), Some("stale_revision"));
                    assert_eq!(
                        serde_json::to_value(handle.metadata()).unwrap(),
                        serde_json::to_value(&metadata).unwrap()
                    );
                    input = json!({"stale_revision":metadata.revision-1,"expected":"refusal"});
                }
                8 => {
                    let path = directory.join("roundtrip.xcs");
                    handle.save_file(path.to_str().unwrap()).unwrap();
                    assert!(!handle.metadata().dirty);
                    let reopened_owner = session(&fonts);
                    let reopened = reopened_owner.client();
                    reopened.open_file(path.to_str().unwrap(), false).unwrap();
                    check(&reopened, &next);
                    reopened_owner
                        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
                        .unwrap();
                    input = json!({"fresh_session_roundtrip":true});
                }
                _ => unreachable!(),
            }
            if kind <= 3 {
                history.truncate(cursor + 1);
                history.push(next);
                cursor += 1;
            }
            check(&handle, &history[cursor]);
            assert_eq!(handle.metadata().can_undo, cursor > 0);
            assert_eq!(handle.metadata().can_redo, cursor + 1 < history.len());
            writeln!(
                trace,
                "{}",
                json!({"seed":seed,"step":step,"kind":kind,"input":input,
                "result":"passed","expected":history[cursor],"resources":resources()})
            )
            .unwrap();
            trace.flush().unwrap();
        }
        handle_owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        drop(handle);
        drop(handle_owner);
        writeln!(
            trace,
            "{}",
            json!({"seed":seed,"result":"complete","after":resources()})
        )
        .unwrap();
    }
}
