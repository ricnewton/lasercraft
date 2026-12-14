//! Finite public admission matrix; synthetic bytes, fixed font, private filesystem.
use image::ImageEncoder;
use lasercraft::{
    model::Shape,
    session::{LiveReply, LiveRequest, NetworkServices, SessionDependencies, SessionHandle},
    text::{FontFaceInput, FontRegistry},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
const SVG_LIMIT: usize = 64 * 1024 * 1024;
const BITMAP_LIMIT: usize = 128 * 1024 * 1024;
const GOOD_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100"><rect x="0" y="0" width="10" height="20" fill="none" stroke="black"/></svg>"#;
const FONT: &[u8] = include_bytes!("../../crates/model/assets/fonts/Lato-Regular.ttf");
fn sha(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
struct Fixture {
    owner: lasercraft::session::SessionOwner,
    h: SessionHandle,
    path: PathBuf,
    trace: File,
}
impl Fixture {
    fn new(name: &str) -> Self {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
            })
            .join("import-resource-faults");
        fs::create_dir_all(&base).unwrap();
        let path = base.join(format!("{name}-{:032x}", rand::random::<u128>()));
        fs::create_dir(&path).unwrap();
        let trace = File::create(path.join("receipts.jsonl")).unwrap();
        let h_owner =
            lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
                device: lasercraft::device::DeviceOwner::new(None),
                fonts: Arc::new(
                    FontRegistry::from_faces(vec![FontFaceInput {
                        bytes: FONT.to_vec(),
                        face_index: 0,
                    }])
                    .unwrap(),
                ),
                network_services: NetworkServices::Disabled,
            })
            .unwrap();
        let h = h_owner.client();
        let mut f = Self {
            owner: h_owner,
            h,
            path,
            trace,
        };
        f.record(json!({"test":name,"source_sha256":sha(include_bytes!("import_resource_faults.rs")),"session_sha256":sha(include_bytes!("../../src/session.rs")),"automation_sha256":sha(include_bytes!("../../src/automation.rs")),"io_sha256":sha(include_bytes!("../../crates/model/src/io.rs")),"raster_sha256":sha(include_bytes!("../../crates/model/src/raster.rs")),"svg_import_sha256":sha(include_bytes!("../../crates/model/src/svg_import.rs")),"font_sha256":sha(FONT),"scope":"public Session + synthetic filesystem; no physical/network/native adapter proof"}));
        f.ok("add_rectangle", json!({"x":20,"y":30,"width":7,"height":9}));
        eprintln!("Import/resource evidence: {}", f.path.display());
        f
    }
    fn record(&mut self, v: Value) {
        writeln!(self.trace, "{v}").unwrap();
        self.trace.flush().unwrap();
    }
    fn request(&self, action: &str, args: Value, stale: bool) -> LiveReply {
        let m = self.h.metadata();
        self.h.request(LiveRequest {
            action: action.into(),
            arguments: args,
            expected_document_id: Some(m.document_id),
            expected_revision: Some(if stale {
                m.revision.saturating_sub(1)
            } else {
                m.revision
            }),
            discard_document_id: None,
        })
    }
    fn ok(&mut self, a: &str, args: Value) -> Value {
        let before = self.h.metadata();
        let r = self.request(a, args.clone(), false);
        self.record(json!({"action":a,"arguments":args,"before":before,"reply":r}));
        assert!(r.ok, "{a}: {r:?}");
        r.result.unwrap()
    }
    fn disk(&self) -> BTreeMap<String, String> {
        fn walk(base: &Path, p: &Path, out: &mut BTreeMap<String, String>) {
            for e in fs::read_dir(p).unwrap() {
                let p = e.unwrap().path();
                if p.file_name().unwrap() == "receipts.jsonl" {
                    continue;
                }
                let name = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
                if p.is_dir() {
                    out.insert(name, "directory".into());
                    walk(base, &p, out);
                } else {
                    out.insert(name, sha(&fs::read(p).unwrap()));
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.path, &self.path, &mut out);
        out
    }
    fn refuse(&mut self, a: &str, args: Value, code: &str, stale: bool) {
        // Seed real Redo and check its content after the refusal, not only flags.
        self.ok(
            "add_rectangle",
            json!({"x":200,"y":210,"width":2,"height":3}),
        );
        let redo = self.h.document();
        rect(redo.shapes.last().unwrap(), [200., 210., 2., 3.]);
        self.ok("undo", json!({}));
        assert!(self.h.metadata().can_redo);
        let before = self.h.editor_snapshot();
        let disk = self.disk();
        let r = self.request(a, args.clone(), stale);
        assert!(!r.ok, "{a}: {r:?}");
        assert_eq!(r.code.as_deref(), Some(code), "{r:?}");
        assert_eq!(
            self.h.editor_snapshot(),
            before,
            "full public editor state on {a}"
        );
        assert_eq!(self.disk(), disk, "filesystem on {a}");
        self.record(json!({"refused_action":a,"arguments":args,"stale":stale,"before":before,"reply":r,"disk":disk}));
        self.ok("redo", json!({}));
        assert_eq!(self.h.document(), redo);
        self.ok("undo", json!({}));
        assert_eq!(self.h.document(), before.0);
    }
    fn finish(mut self) {
        self.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        self.record(json!({"joined":true,"final_session":self.h.metadata(),"disk":self.disk()}));
    }
}
fn rect(s: &Shape, want: [f64; 4]) {
    let Shape::Rectangle {
        x,
        y,
        width,
        height,
        ..
    } = s
    else {
        panic!("expected rectangle")
    };
    assert_eq!([*x, *y, *width, *height], want);
}
fn png() -> Vec<u8> {
    let mut out = vec![];
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            &[17, 34, 51, 68, 85, 102],
            2,
            1,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    out
}
fn valid_bitmap(f: &mut Fixture, path: &Path, bytes: &[u8], accepted_import_index: usize) {
    let before = f.h.document();
    let r = f.ok("import_bitmap_file", json!({"path":path,"width_mm":20}));
    let d = f.h.document();
    assert_eq!(d.shapes.len(), before.shapes.len() + 1);
    let Shape::Bitmap {
        id,
        asset,
        transform,
        ..
    } = d.shapes.last().unwrap()
    else {
        panic!("bitmap missing")
    };
    assert_eq!(r["id"], *id);
    assert_eq!(asset.info.pixel_width, 2);
    assert_eq!(asset.info.pixel_height, 1);
    assert_eq!(asset.info.sha256, sha(bytes));
    assert_eq!(
        asset.info.rgba_sha256,
        sha(&[17, 34, 51, 255, 68, 85, 102, 255])
    );
    assert_eq!(
        asset.asset().unwrap().rgba_bytes(),
        [17, 34, 51, 255, 68, 85, 102, 255]
    );
    assert_eq!(
        [
            transform.scale_x,
            transform.scale_y,
            transform.skew_x,
            transform.skew_y,
            transform.translate_x,
            transform.translate_y
        ],
        [
            10.,
            10.,
            0.,
            0.,
            140. + 4. * accepted_import_index as f64,
            145. + 4. * accepted_import_index as f64
        ]
    );
    f.ok("undo", json!({}));
    assert_eq!(f.h.document(), before);
}
#[test]
fn svg_file_exact_parser_budget_and_late_parse_refusal_preserve_history_then_recover() {
    assert_eq!(lasercraft::svg_import::MAX_SVG_BYTES, SVG_LIMIT);
    let mut f = Fixture::new("svg");
    let valid = f.path.join("good.svg");
    fs::write(&valid, GOOD_SVG).unwrap();
    let start = GOOD_SVG.find("</svg>").unwrap();
    let padded = format!(
        "{}<!--{}-->{}",
        &GOOD_SVG[..start],
        "x".repeat(SVG_LIMIT - GOOD_SVG.len() - 7),
        &GOOD_SVG[start..]
    );
    assert_eq!(padded.len(), SVG_LIMIT);
    let exact = f.path.join("exact.svg");
    fs::write(&exact, &padded).unwrap();
    f.ok("import_svg_file", json!({"path":exact}));
    rect(
        f.h.document().shapes.last().unwrap(),
        [145., 140., 10., 20.],
    );
    f.ok("undo", json!({}));
    let over = f.path.join("over.svg");
    fs::write(&over, format!("{padded} ")).unwrap();
    let late = f.path.join("late.svg");
    fs::write(&late, GOOD_SVG.replace("</svg>", "<circle r=\"0\"/></svg>")).unwrap();
    for (index, p) in [&over, &late].into_iter().enumerate() {
        f.refuse(
            "import_svg_file",
            json!({"path":p}),
            "validation_error",
            false,
        );
        f.ok("import_svg_file", json!({"path":valid}));
        rect(
            f.h.document().shapes.last().unwrap(),
            [149. + 4. * index as f64, 144. + 4. * index as f64, 10., 20.],
        );
        f.ok("undo", json!({}));
    }
    assert_eq!(lasercraft::model::MAX_FILE_BYTES, 256 * 1024 * 1024);
    let outer = f.path.join("outer-limit.svg");
    File::create(&outer)
        .unwrap()
        .set_len(lasercraft::model::MAX_FILE_BYTES as u64 + 1)
        .unwrap();
    f.refuse(
        "import_svg_file",
        json!({"path":outer}),
        "file_error",
        false,
    );
    f.ok("import_svg_file", json!({"path":valid}));
    rect(
        f.h.document().shapes.last().unwrap(),
        [157., 152., 10., 20.],
    );
    f.refuse(
        "import_svg_file",
        json!({"path":f.path.join("missing.svg")}),
        "file_error",
        false,
    );
    f.ok("import_svg_file", json!({"path":valid}));
    rect(
        f.h.document().shapes.last().unwrap(),
        [161., 156., 10., 20.],
    );
    f.finish();
}
#[test]
fn bitmap_file_path_encoding_and_budget_refusals_keep_pixels_history_and_next_import() {
    assert_eq!(lasercraft::raster::MAX_ENCODED_BYTES, BITMAP_LIMIT);
    let mut f = Fixture::new("bitmap");
    let bytes = png();
    let valid = f.path.join("literal.png");
    fs::write(&valid, &bytes).unwrap();
    let invalid = f.path.join("broken.png");
    fs::write(&invalid, b"not a supported image").unwrap();
    let truncated = f.path.join("truncated.png");
    fs::write(&truncated, &bytes[..bytes.len() / 2]).unwrap();
    let oversized = f.path.join("over.png");
    File::create(&oversized)
        .unwrap()
        .set_len((BITMAP_LIMIT + 1) as u64)
        .unwrap();
    for (index, (args, code, stale)) in [
        (json!({"path":""}), "invalid_arguments", false),
        (
            json!({"path":f.path.join("missing.png")}),
            "file_error",
            false,
        ),
        (json!({"path":invalid}), "unsupported_raster", false),
        (json!({"path":truncated}), "invalid_raster", false),
        (json!({"path":oversized}), "file_error", false),
        (json!({"path":valid,"width_mm":0}), "invalid_raster", false),
        (json!({"path":valid}), "stale_revision", true),
    ]
    .into_iter()
    .enumerate()
    {
        f.refuse("import_bitmap_file", args, code, stale);
        valid_bitmap(&mut f, &valid, &bytes, index);
    }
    f.finish();
}
fn text_spec(text: &str, font: &str, size: f64) -> Value {
    named_text_spec(text, "Lato", font, size)
}
fn named_text_spec(text: &str, family: &str, font: &str, size: f64) -> Value {
    json!({"spec":{"text":text,"font":{"family":family,"sha256":font},"font_size_pt":size},"placement":{"center_x_mm":100,"baseline_y_mm":80}})
}
#[test]
fn text_missing_font_invalid_input_and_budget_refusals_keep_source_history_then_recover() {
    let mut f = Fixture::new("text");
    let font = sha(FONT);
    assert_eq!(lasercraft::text::MAX_TEXT_BYTES, 4096);
    for (text, family, hash, size, code) in [
        ("A", "Papyrus", "0".repeat(64), 36., "font_unavailable"),
        ("bad\tline", "Lato", font.clone(), 36., "unsupported_text"),
        ("A", "Lato", font.clone(), 0., "invalid_document"),
        (
            &"A".repeat(4097),
            "Lato",
            font.clone(),
            36.,
            "text_resource_limit",
        ),
    ] {
        f.refuse(
            "add_text",
            named_text_spec(text, family, &hash, size),
            code,
            false,
        );
        let before = f.h.document();
        let r = f.ok("add_text", text_spec("O8", &font, 36.));
        let d = f.h.document();
        let Shape::Text { id, spec, .. } = d.shapes.last().unwrap() else {
            panic!("text missing")
        };
        assert_eq!(r["id"], *id);
        assert_eq!(spec.text, "O8");
        assert_eq!(spec.font.sha256, font);
        assert_eq!(spec.font.face_index, 0);
        assert_eq!(spec.font_size_pt, 36.);
        f.ok("undo", json!({}));
        assert_eq!(f.h.document(), before);
    }
    f.finish();
}
#[test]
fn svg_export_preflight_and_final_replace_refuse_without_disk_damage_then_same_path_recovers() {
    let mut f = Fixture::new("export");
    let destination = f.path.join("drawing.svg");
    let sentinel = b"prior export must survive";
    fs::write(&destination, sentinel).unwrap();
    let pixels = png();
    let input = f.path.join("literal.png");
    fs::write(&input, &pixels).unwrap();
    f.ok("import_bitmap_file", json!({"path":input,"width_mm":20}));
    f.ok("export_svg_file", json!({"path":destination}));
    let embedded = fs::read_to_string(&destination).unwrap();
    assert!(embedded.contains("<image") && embedded.contains("data:image/png;base64,"));
    f.ok("undo", json!({})); // remove bitmap; helper's history roundtrip left it as latest edit
    let before = f.h.editor_snapshot();
    let disk_before = f.disk();
    f.ok("export_svg_file", json!({"path":destination}));
    assert_eq!(f.h.editor_snapshot(), before);
    let svg = fs::read_to_string(&destination).unwrap();
    let parsed = roxmltree::Document::parse(&svg).unwrap();
    let rs = parsed
        .descendants()
        .filter(|n| n.has_tag_name("rect"))
        .collect::<Vec<_>>();
    assert_eq!(rs.len(), 1);
    for (k, v) in [("x", 20.), ("y", 30.), ("width", 7.), ("height", 9.)] {
        assert_eq!(rs[0].attribute(k).unwrap().parse::<f64>().unwrap(), v);
    }
    let mut expected = disk_before;
    expected.insert("drawing.svg".into(), sha(svg.as_bytes()));
    assert_eq!(f.disk(), expected);
    let collision = f.path.join("collision.svg");
    fs::create_dir(&collision).unwrap();
    fs::write(collision.join("sentinel"), b"preserved child").unwrap();
    f.refuse(
        "export_svg_file",
        json!({"path":collision}),
        "file_error",
        false,
    );
    assert_eq!(
        fs::read(collision.join("sentinel")).unwrap(),
        b"preserved child"
    );
    fs::remove_file(collision.join("sentinel")).unwrap();
    fs::remove_dir(&collision).unwrap();
    let before = f.h.editor_snapshot();
    f.ok("export_svg_file", json!({"path":collision}));
    assert_eq!(f.h.editor_snapshot(), before);
    assert!(roxmltree::Document::parse(&fs::read_to_string(&collision).unwrap()).is_ok());
    f.finish();
}
// Input-authored rectangle ledger: production parser/output is never the oracle.
type ImportLedger = BTreeMap<u64, [f64; 4]>;
fn check_import_ledger(document: &lasercraft::model::Document, expected: &ImportLedger) {
    assert!(document.groups.is_empty());
    assert_eq!(document.shapes.len(), expected.len());
    let mut actual = BTreeMap::new();
    for shape in &document.shapes {
        let Shape::Rectangle {
            id,
            x,
            y,
            width,
            height,
            ..
        } = shape
        else {
            panic!("unexpected imported shape")
        };
        assert!(actual.insert(*id, [*x, *y, *width, *height]).is_none());
    }
    assert_eq!(&actual, expected);
}
fn check_export_ledger(svg: &str, expected: &ImportLedger) {
    let xml = roxmltree::Document::parse(svg).unwrap();
    let root = xml.root_element();
    assert_eq!(
        root.tag_name().namespace(),
        Some("http://www.w3.org/2000/svg")
    );
    assert_eq!(root.tag_name().name(), "svg");
    assert!(root.attributes().all(|a| a.namespace().is_none()));
    let attrs: BTreeMap<_, _> = root.attributes().map(|a| (a.name(), a.value())).collect();
    assert_eq!(
        attrs,
        BTreeMap::from([
            ("width", "300mm"),
            ("height", "300mm"),
            ("viewBox", "0 0 300 300"),
            ("fill", "none"),
            ("stroke", "#000"),
            ("stroke-width", "0.2")
        ])
    );
    let mut actual = Vec::new();
    for node in root.descendants().filter(|n| n.is_element() && *n != root) {
        assert_eq!(node.parent(), Some(root), "unexpected nested SVG geometry");
        assert_eq!(node.tag_name().namespace(), root.tag_name().namespace());
        match node.tag_name().name() {
            "title" => assert_eq!(node.attributes().len(), 0),
            "rect" => {
                assert!(node.attributes().all(|a| a.namespace().is_none()));
                assert_eq!(
                    node.attributes().len(),
                    4,
                    "unexpected transform/style/geometry attribute"
                );
                actual.push(
                    ["x", "y", "width", "height"]
                        .map(|key| node.attribute(key).unwrap().parse::<f64>().unwrap()),
                );
            }
            other => panic!("unexpected export element {other}"),
        }
    }
    let mut expected: Vec<_> = expected.values().copied().collect();
    let order = |a: &[f64; 4], b: &[f64; 4]| a.partial_cmp(b).unwrap();
    actual.sort_by(order);
    expected.sort_by(order);
    assert_eq!(actual, expected);
}
#[test]
fn export_oracle_rejects_transforms_scale_and_hidden_extra_geometry() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="300mm" height="300mm" viewBox="0 0 300 300" fill="none" stroke="#000" stroke-width="0.2"><rect x="20" y="30" width="7" height="9"/></svg>"##;
    let ledger = BTreeMap::from([(1, [20., 30., 7., 9.])]);
    check_export_ledger(svg, &ledger);
    for changed in [
        svg.replace("<rect", "<rect transform=\"translate(10 0)\""),
        svg.replace("0 0 300 300", "0 0 600 600"),
        svg.replace("300mm", "600mm"),
        svg.replacen("width=", "xmlns:x=\"urn:test\" x:width=", 1),
        svg.replace("<rect", "<rect style=\"display:none\""),
        svg.replace("</svg>", "<path d=\"M0 0L10 10\"/></svg>"),
    ] {
        assert!(std::panic::catch_unwind(|| check_export_ledger(&changed, &ledger)).is_err());
    }
}
#[cfg(target_os = "linux")]
fn import_resources() -> Value {
    json!({"fds":fs::read_dir("/proc/self/fd").unwrap().count(),
        "threads":fs::read_dir("/proc/self/task").unwrap().count(),
        "memory":fs::read_to_string("/proc/self/status").unwrap().lines()
            .filter(|s|s.starts_with("VmRSS:")||s.starts_with("VmHWM:")).collect::<Vec<_>>(),
        "scope":"shared test process, not per-session allocation proof"})
}
#[cfg(not(target_os = "linux"))]
fn import_resources() -> Value {
    json!({"unavailable": "process counters need Linux /proc"})
}
#[test]
fn seeded_svg_import_export_history_refusals_and_recovery() {
    use rand::{Rng, SeedableRng, rngs::StdRng};
    let seeds: u64 = std::env::var("LASERCRAFT_IMPORT_SEQUENCE_SEEDS")
        .map(|s| s.parse().expect("seed count"))
        .unwrap_or(1);
    assert!((1..=100).contains(&seeds));
    for seed in 0..seeds {
        let mut f = Fixture::new(&format!("sequence-{seed:03}"));
        let mut rng = StdRng::seed_from_u64(seed);
        // Fixture's one authored rectangle is an actual undoable transaction.
        let id = f.h.document().shapes[0].id();
        let mut history = vec![
            ImportLedger::new(),
            BTreeMap::from([(id, [20., 30., 7., 9.])]),
        ];
        let mut cursor = 1usize;
        let mut accepted_imports = 0usize;
        let mut force_valid = false;
        let mut refusals = 0usize;
        let mut recoveries = 0usize;
        let destination = f.path.join("sequence.svg");
        f.record(json!({"seed":seed,"operations":100,"resources_before":import_resources(),
            "generator":"StdRng frozen Cargo.lock; first11 steps force all8 classes and every refusal recovery",
            "lock_sha256":sha(include_bytes!("../../Cargo.lock")),
            "oracle":"authored rectangle ledger and history; returned IDs opaque; cascade survives Undo",
            "limits":"rectangle SVG only; no bitmap/text generator, adapters or crash durability"}));
        for step in 0..100 {
            let prefix = [0, 1, 2, 3, 4, 5, 0, 6, 0, 7, 0];
            let requested = if step < prefix.len() {
                prefix[step]
            } else {
                rng.random_range(0..8)
            };
            let kind = if force_valid || (step == 99 && requested >= 5) {
                0
            } else {
                requested
            };
            let recovering = force_valid;
            force_valid = false;
            let before = f.h.editor_snapshot();
            let disk = f.disk();
            let mut next = history[cursor].clone();
            let mut input = json!({});
            f.record(json!({"seed":seed,"step":step,"phase":"before","kind":kind,
                "expected":next,"history_cursor":cursor,"accepted_imports":accepted_imports}));
            match kind {
                0 | 1 => {
                    // Generate accepted geometry within the document, including late cascade centres.
                    let center = 150. + 4. * (accepted_imports % 38) as f64;
                    let max_size = ((300. - center) * 2.).min(30.) as u32;
                    let width = rng.random_range(2..=max_size) as f64;
                    let height = rng.random_range(2..=max_size) as f64;
                    let svg = format!(
                        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100"><rect x="0" y="0" width="{width}" height="{height}" fill="none" stroke="black"/></svg>"#
                    );
                    let result = if kind == 0 {
                        f.ok("import_svg", json!({"svg":svg}))
                    } else {
                        let source = f.path.join("input.svg");
                        fs::write(&source, &svg).unwrap();
                        let result = f.ok("import_svg_file", json!({"path":source}));
                        let mut expected_disk = disk.clone();
                        expected_disk.insert("input.svg".into(), sha(svg.as_bytes()));
                        assert_eq!(f.disk(), expected_disk);
                        result
                    };
                    let id = result["id"].as_u64().unwrap();
                    let rectangle = [center - width / 2., center - height / 2., width, height];
                    assert!(next.insert(id, rectangle).is_none());
                    accepted_imports += 1;
                    history.truncate(cursor + 1);
                    history.push(next);
                    cursor += 1;
                    input = json!({"id":id,"width":width,"height":height,"expected_rectangle":rectangle});
                    if recovering {
                        recoveries += 1;
                    }
                }
                2 => {
                    let result = f.ok("undo", json!({}));
                    assert_eq!(result["changed"], cursor > 0);
                    cursor = cursor.saturating_sub(1);
                }
                3 => {
                    let changed = cursor + 1 < history.len();
                    assert_eq!(f.ok("redo", json!({}))["changed"], changed);
                    if changed {
                        cursor += 1;
                    }
                }
                4 => {
                    f.ok("export_svg_file", json!({"path":destination}));
                    assert_eq!(f.h.editor_snapshot(), before);
                    let svg = fs::read_to_string(&destination).unwrap();
                    check_export_ledger(&svg, &history[cursor]);
                    let mut expected_disk = disk.clone();
                    expected_disk.insert("sequence.svg".into(), sha(svg.as_bytes()));
                    assert_eq!(f.disk(), expected_disk);
                }
                5..=7 => {
                    let (action, args, code, stale) = match kind {
                        5 => (
                            "import_svg",
                            json!({"svg":"<svg><rect"}),
                            "validation_error",
                            false,
                        ),
                        6 => (
                            "import_svg_file",
                            json!({"path":f.path.join("absent.svg")}),
                            "file_error",
                            false,
                        ),
                        _ => (
                            "import_svg",
                            json!({"svg":GOOD_SVG}),
                            "stale_revision",
                            true,
                        ),
                    };
                    let result = f.request(action, args.clone(), stale);
                    assert!(!result.ok);
                    assert_eq!(result.code.as_deref(), Some(code));
                    assert_eq!(f.h.editor_snapshot(), before);
                    assert_eq!(f.disk(), disk);
                    input = json!({"action":action,"arguments":args,"reply":result});
                    refusals += 1;
                    force_valid = true;
                }
                _ => unreachable!(),
            }
            check_import_ledger(&f.h.document(), &history[cursor]);
            let metadata = f.h.metadata();
            assert_eq!(metadata.can_undo, cursor > 0);
            assert_eq!(metadata.can_redo, cursor + 1 < history.len());
            if matches!(kind, 0 | 2 | 3) {
                assert_eq!(f.disk(), disk);
            }
            f.record(json!({"seed":seed,"step":step,"phase":"after","kind":kind,
                "input":input,"expected":history[cursor],"history_cursor":cursor,
                "accepted_imports":accepted_imports,"metadata":metadata}));
        }
        assert!(!force_valid);
        assert_eq!(refusals, recoveries);
        f.record(
            json!({"seed":seed,"refusals":refusals,"recoveries":recoveries,
            "resources_before_join":import_resources()}),
        );
        let joined_path = f.path.join("joined-resources.json");
        f.finish();
        fs::write(
            joined_path,
            serde_json::to_vec_pretty(&import_resources()).unwrap(),
        )
        .unwrap();
    }
}
#[test]
fn import_ledger_detects_geometry_loss_even_when_counts_and_ids_match() {
    let f = Fixture::new("ledger-negative");
    let d = f.h.document();
    let id = d.shapes[0].id();
    check_import_ledger(&d, &BTreeMap::from([(id, [20., 30., 7., 9.])]));
    assert!(
        std::panic::catch_unwind(|| check_import_ledger(
            &d,
            &BTreeMap::from([(id, [21., 30., 7., 9.])])
        ))
        .is_err()
    );
    f.finish();
}
