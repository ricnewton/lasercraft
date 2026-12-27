use lasercraft::composition::SelectionTarget;
use lasercraft::material_catalogue::{
    CatalogError, CatalogueCache, RecipeKey, Thickness, import_snapshot,
};
use lasercraft::model::{Document, ProcessSettings, ProcessingMode};
use lasercraft::{Controller, automation::run_action, session::LiveRequest};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

struct TestDir(PathBuf);
impl TestDir {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "lasercraft-catalogue-test-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn recipe(id: i64, power_code: &str, mode: &str, process: &str, power: u64, speed: u64) -> Value {
    json!({"id":id,"materialId":7,"deviceMode":{"code":"ZH009"},"processHead":{"code":"LASER"},
        "laserSource":{"code":"blue"},"laserPower":{"code":power_code},
        "processingMode":{"code":mode},"processingType":{"code":process},
        "planType":null,"isDefault":false,"power":power,"speed":speed,"repeat":1,
        "cuttingDrop":false,"cuttingDropValue":0,"zLayers":0,"novelVendorField":false})
}

fn synthetic_snapshot(root: &Path) {
    fs::create_dir_all(root.join("list")).unwrap();
    fs::create_dir_all(root.join("detail")).unwrap();
    let list = json!({"code":0,"message":"","data":{"pagination":{"total":2,"current":1,"pageSize":100},
        "materials":[{"id":7,"channel":"xtool","name":{"en":"3 mm synthetic Birch"},"thickness":null},
        {"id":8,"channel":"xtool","name":{"en":"Unspecified synthetic sheet"},"thickness":null}]}});
    let list_bytes = serde_json::to_vec(&list).unwrap();
    fs::write(root.join("list/0001.json"), &list_bytes).unwrap();
    let mut details = serde_json::Map::new();
    for (id, thickness, rows) in [
        (
            7,
            json!(3.0),
            vec![
                recipe(17, "20", "LASER_PLANE", "VECTOR_CUTTING", 90, 6),
                recipe(17, "20", "RELIEF_PROCESS", "VECTOR_CUTTING", 90, 6),
                recipe(18, "10", "LASER_PLANE", "VECTOR_CUTTING", 90, 4),
                recipe(19, "20", "LASER_PLANE", "FILL_VECTOR_ENGRAVING", 40, 200),
            ],
        ),
        (
            8,
            json!(0),
            vec![recipe(20, "20", "LASER_PLANE", "VECTOR_ENGRAVING", 50, 75)],
        ),
    ] {
        let detail = json!({"code":0,"message":"","data":{"id":id,"channel":"xtool","name":{"en":format!("Synthetic {id}")},
            "thickness":thickness,"machineParas":rows,"unknownMaterialField":[1,2,3]}});
        let bytes = serde_json::to_vec(&detail).unwrap();
        fs::write(root.join(format!("detail/{id}.json")), &bytes).unwrap();
        details.insert(id.to_string(), json!({"sha256":hash(&bytes),"machine_paras":detail["data"]["machineParas"].as_array().unwrap().len(),"channel":"xtool"}));
    }
    let manifest = json!({"source":"synthetic","app_version":"1.9.11","extension_version":"1.9.36",
        "started_at_utc":"2026-10-10T00:00:00Z","finished_at_utc":"2026-10-10T00:00:01Z",
        "request":{"device":"ZH009","powers":["20"],"pageSize":100},
        "list_url":"https://example.invalid/search","detail_url_template":"https://example.invalid/{id}",
        "list_total":2,"official_ids":[7,8],"pages":[{"page":1,"count":2,"sha256":hash(&list_bytes)}],
        "details":details,"failures":{},"complete_for_query":true});
    fs::write(
        root.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
}

#[test]
fn strict_import_publishes_only_after_valid_source_and_cache_write() {
    let tmp = TestDir::new();
    let source = tmp.path().join("source");
    synthetic_snapshot(&source);
    let cache = tmp.path().join("catalogue.json");
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let before = handle.metadata();
    let loaded = handle.action(
        "import_material_catalogue",
        json!({"source_path":source,"cache_path":cache}),
        false,
    );
    assert!(loaded.ok, "{:?}", loaded.error);
    let digest = loaded.result.unwrap()["snapshot_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(handle.metadata().revision, before.revision);
    assert_eq!(handle.metadata().dirty, before.dirty);
    assert_eq!(
        CatalogueCache::new(cache.clone())
            .load()
            .unwrap()
            .snapshot_sha256()
            .unwrap(),
        digest
    );

    let missing = handle.action(
        "import_material_catalogue",
        json!({"source_path":tmp.path().join("missing"),"cache_path":cache}),
        false,
    );
    assert!(!missing.ok);
    let unwritable = handle.action(
        "import_material_catalogue",
        json!({"source_path":source,"cache_path":tmp.path()}),
        false,
    );
    assert!(!unwritable.ok);
    assert_eq!(
        handle
            .action("material_catalogue_status", json!({}), false)
            .result
            .unwrap()["snapshot_sha256"],
        digest
    );
    assert_eq!(handle.metadata().revision, before.revision);
    assert_eq!(handle.metadata().dirty, before.dirty);
    assert_eq!(
        CatalogueCache::new(cache)
            .load()
            .unwrap()
            .snapshot_sha256()
            .unwrap(),
        digest
    );
}

#[test]
fn material_category_uses_captured_category_code_without_name_inference() {
    for (detail_fields, list_fields, expected) in [
        (
            json!({"categoryCode":"Wood","category":"Legacy"}),
            json!({}),
            json!("Wood"),
        ),
        (json!({}), json!({"categoryCode":"Wood"}), json!("Wood")),
        (
            json!({"category":{"code":"Acrylic"}}),
            json!({}),
            json!("Acrylic"),
        ),
        (
            json!({"categoryCode":null,"category":"Wood"}),
            json!({}),
            Value::Null,
        ),
        (
            json!({"categoryCode":"FutureCategory"}),
            json!({}),
            json!("FutureCategory"),
        ),
        (json!({}), json!({}), Value::Null),
    ] {
        let tmp = TestDir::new();
        let source = tmp.path().join("source");
        synthetic_snapshot(&source);
        let detail_path = source.join("detail/7.json");
        let mut detail: Value = serde_json::from_slice(&fs::read(&detail_path).unwrap()).unwrap();
        detail["data"]
            .as_object_mut()
            .unwrap()
            .extend(detail_fields.as_object().unwrap().clone());
        let detail_bytes = serde_json::to_vec(&detail).unwrap();
        fs::write(detail_path, &detail_bytes).unwrap();
        let list_path = source.join("list/0001.json");
        let mut list: Value = serde_json::from_slice(&fs::read(&list_path).unwrap()).unwrap();
        list["data"]["materials"][0]
            .as_object_mut()
            .unwrap()
            .extend(list_fields.as_object().unwrap().clone());
        let list_bytes = serde_json::to_vec(&list).unwrap();
        fs::write(list_path, &list_bytes).unwrap();
        let manifest_path = source.join("manifest.json");
        let mut manifest: Value =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        manifest["details"]["7"]["sha256"] = json!(hash(&detail_bytes));
        manifest["pages"][0]["sha256"] = json!(hash(&list_bytes));
        fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let cache = tmp.path().join("library.json");
        CatalogueCache::new(cache.clone())
            .replace(&import_snapshot(&source).unwrap())
            .unwrap();
        let mut controller = Controller::new();
        let before = controller.json().unwrap();
        let loaded = run_action(
            &mut controller,
            "load_material_catalogue",
            json!({"path":cache}),
        )
        .unwrap();
        let summary = run_action(
            &mut controller,
            "material_summary",
            json!({"material_id":7,"expected_snapshot_sha256":loaded["snapshot_sha256"]}),
        )
        .unwrap();
        assert_eq!(summary["material"]["category"], expected);
        let search = run_action(
            &mut controller,
            "search_materials",
            json!({"query":"","offset":0,"limit":20}),
        )
        .unwrap();
        assert_eq!(search["materials"][0]["category"], expected);
        assert_eq!(controller.json().unwrap(), before);
    }
}

#[test]
fn material_summary_requires_matching_snapshot_and_finds_off_page_material() {
    let tmp = TestDir::new();
    synthetic_snapshot(tmp.path());
    let cache = tmp.path().join("library.json");
    CatalogueCache::new(cache.clone())
        .replace(&import_snapshot(tmp.path()).unwrap())
        .unwrap();
    let mut controller = Controller::new();
    assert_eq!(
        run_action(
            &mut controller,
            "material_summary",
            json!({"material_id":8,"expected_snapshot_sha256":"0".repeat(64)})
        )
        .unwrap_err()
        .code,
        "catalogue_not_loaded"
    );
    let digest = run_action(
        &mut controller,
        "load_material_catalogue",
        json!({"path":cache}),
    )
    .unwrap()["snapshot_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let summary = run_action(
        &mut controller,
        "material_summary",
        json!({"material_id":8,"expected_snapshot_sha256":digest}),
    )
    .unwrap();
    assert_eq!(summary["material"]["names"]["en"], "Synthetic 8");
    assert_eq!(summary["material"]["id"], 8);
    assert_eq!(
        run_action(
            &mut controller,
            "material_summary",
            json!({"material_id":8,"expected_snapshot_sha256":"0".repeat(64)})
        )
        .unwrap_err()
        .code,
        "stale_catalogue"
    );
    assert_eq!(
        run_action(
            &mut controller,
            "material_summary",
            json!({"material_id":999,"expected_snapshot_sha256":digest})
        )
        .unwrap_err()
        .code,
        "material_not_found"
    );
}

#[test]
fn cli_and_mcp_strict_import_share_digest() {
    let tmp = TestDir::new();
    let source = tmp.path().join("source");
    synthetic_snapshot(&source);
    let cli_cache = tmp.path().join("cli.json");
    let mcp_cache = tmp.path().join("mcp.json");
    let cli = Command::new(env!("CARGO_BIN_EXE_lasercraft-cli"))
        .arg("stream")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn();
    let mut cli = cli.unwrap();
    writeln!(cli.stdin.take().unwrap(), "{}", json!({"action":"import_material_catalogue","arguments":{"source_path":source,"cache_path":cli_cache}})).unwrap();
    let output = cli.wait_with_output().unwrap();
    assert!(output.status.success());
    let line: Value = serde_json::from_slice(
        output
            .stdout
            .split(|b| *b == b'\n')
            .find(|line| !line.is_empty())
            .unwrap(),
    )
    .unwrap();
    let cli_digest = &line["result"]["snapshot_sha256"];
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_lasercraft-mcp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = mcp.stdin.as_mut().unwrap();
        writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}})).unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized","params":{}})
        )
        .unwrap();
        writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"import_material_catalogue","arguments":{"source_path":source,"cache_path":mcp_cache}}})).unwrap();
    }
    drop(mcp.stdin.take());
    let output = mcp.wait_with_output().unwrap();
    assert!(output.status.success());
    let line: Value = serde_json::from_slice(
        output
            .stdout
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .nth(1)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        line["result"]["structuredContent"]["snapshot_sha256"],
        *cli_digest
    );
}

fn key(
    material_id: i64,
    power: &str,
    mode: &str,
    process: &str,
    thickness: Thickness,
) -> RecipeKey {
    RecipeKey {
        material_id,
        device_code: "ZH009".into(),
        head_code: "LASER".into(),
        laser_source_code: Some("blue".into()),
        laser_power_code: power.into(),
        processing_mode: mode.into(),
        processing_type: process.into(),
        thickness,
        plan_type: None,
    }
}

#[test]
fn imports_full_records_and_resolves_only_the_exact_variant() {
    let tmp = TestDir::new();
    synthetic_snapshot(tmp.path());
    let catalogue = import_snapshot(tmp.path()).unwrap();
    assert_eq!(catalogue.provenance.material_count, 2);
    assert_eq!(catalogue.provenance.recipe_count, 5);
    assert_eq!(
        catalogue.material(7).unwrap().raw_detail["unknownMaterialField"],
        json!([1, 2, 3])
    );
    let (total, result) = catalogue.search("birch", 0, 10).unwrap();
    assert_eq!((total, result.len()), (1, 1));
    let exact = key(
        7,
        "20",
        "LASER_PLANE",
        "VECTOR_CUTTING",
        Thickness::measured("3.000").unwrap(),
    );
    let variant = catalogue.resolve_exact(&exact, None).unwrap();
    assert_eq!(variant.id, 17);
    assert_eq!(variant.projection.settings.unwrap().speed_mm_s, 6.0);
    assert!(
        variant
            .projection
            .unmodelled_fields
            .contains(&"novelVendorField".into())
    );
    assert!(variant.projection.active_unmodelled_fields.is_empty());
    assert_eq!(variant.raw["isDefault"], false);
    assert!(matches!(
        catalogue.resolve_exact(
            &key(
                7,
                "10",
                "LASER_PLANE",
                "VECTOR_CUTTING",
                Thickness::measured("3.2").unwrap()
            ),
            None
        ),
        Err(CatalogError::MissingExactMatch)
    ));
    assert!(matches!(
        catalogue.resolve_exact(
            &key(
                7,
                "40",
                "LASER_PLANE",
                "VECTOR_CUTTING",
                Thickness::measured("3").unwrap()
            ),
            None
        ),
        Err(CatalogError::MissingExactMatch)
    ));
    let mut wrong_head = exact.clone();
    wrong_head.head_code = "PRINTER".into();
    assert!(matches!(
        catalogue.resolve_exact(&wrong_head, None),
        Err(CatalogError::MissingExactMatch)
    ));
    let mut wrong_source = exact.clone();
    wrong_source.laser_source_code = Some("red".into());
    assert!(matches!(
        catalogue.resolve_exact(&wrong_source, None),
        Err(CatalogError::MissingExactMatch)
    ));
    assert!(matches!(
        catalogue.resolve_exact(&exact, Some(18)),
        Err(CatalogError::MissingExactMatch)
    ));
    assert!(
        catalogue
            .resolve_exact(
                &key(
                    7,
                    "20",
                    "RELIEF_PROCESS",
                    "VECTOR_CUTTING",
                    Thickness::measured("3").unwrap()
                ),
                Some(17)
            )
            .unwrap()
            .projection
            .settings
            .is_none()
    );
    assert_eq!(
        catalogue
            .resolve_exact(
                &key(
                    8,
                    "20",
                    "LASER_PLANE",
                    "VECTOR_ENGRAVING",
                    Thickness::Unspecified
                ),
                None
            )
            .unwrap()
            .id,
        20
    );
    assert!(Thickness::measured("0").is_err());
    let mut active = catalogue.clone();
    let row = &mut active.materials[0].raw_detail["machineParas"][0];
    row["cuttingDrop"] = json!(true);
    row["cuttingDropValue"] = json!(1);
    row["zLayers"] = json!(1);
    row["novelVendorField"] = json!(true);
    let blocked = active.resolve_exact(&exact, None).unwrap();
    assert!(blocked.projection.settings.is_none());
    assert_eq!(
        blocked.projection.active_unmodelled_fields,
        [
            "cuttingDrop",
            "cuttingDropValue",
            "novelVendorField",
            "zLayers"
        ]
    );
    assert!(
        blocked
            .projection
            .unsupported_reason
            .unwrap()
            .contains("cuttingDrop")
    );
    assert!(matches!(
        active.resolve_exact(&exact, Some(18)),
        Err(CatalogError::MissingExactMatch)
    ));
    let mut ambiguous = catalogue.clone();
    let copy = &mut ambiguous.materials[0].raw_detail["machineParas"];
    let mut second = copy[0].clone();
    second["id"] = json!(99);
    copy.as_array_mut().unwrap().push(second);
    assert!(
        matches!(ambiguous.resolve_exact(&exact,None),Err(CatalogError::Ambiguous(ids)) if ids == vec![17,99])
    );
}

#[test]
fn rejects_corruption_and_preserves_last_good_cache() {
    let tmp = TestDir::new();
    synthetic_snapshot(tmp.path());
    let catalogue = import_snapshot(tmp.path()).unwrap();
    let cache = CatalogueCache::new(tmp.path().join("cache/catalogue-v1.json"));
    cache.replace(&catalogue).unwrap();
    assert_eq!(cache.load().unwrap().provenance.recipe_count, 5);
    let detail_path = tmp.path().join("detail/7.json");
    let mut tampered: Value = serde_json::from_slice(&fs::read(&detail_path).unwrap()).unwrap();
    tampered["data"]["machineParas"][0]["speed"] = json!(999);
    fs::write(&detail_path, serde_json::to_vec(&tampered).unwrap()).unwrap();
    assert!(import_snapshot(tmp.path()).is_err());
    assert_eq!(cache.load().unwrap().provenance.recipe_count, 5);
    let mut invalid = catalogue.clone();
    invalid.provenance.material_count = 999;
    assert!(cache.replace(&invalid).is_err());
    assert_eq!(cache.load().unwrap().provenance.material_count, 2);
    let manifest_path = tmp.path().join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    manifest["app_version"] = json!("");
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(import_snapshot(tmp.path()).is_err());
    assert_eq!(cache.load().unwrap().provenance.material_count, 2);
    let cache_path = tmp.path().join("cache/catalogue-v1.json");
    let mut corrupted = fs::read(&cache_path).unwrap();
    corrupted[10] ^= 1;
    fs::write(cache_path, corrupted).unwrap();
    assert!(cache.load().is_err());
}

#[test]
fn invalid_recipe_ids_cannot_replace_a_loaded_catalogue() {
    let tmp = TestDir::new();
    synthetic_snapshot(tmp.path());
    let good = import_snapshot(tmp.path()).unwrap();
    let good_path = tmp.path().join("cache/good.json");
    let good_cache = CatalogueCache::new(good_path.clone());
    good_cache.replace(&good).unwrap();
    let mut controller = Controller::new();
    let digest = run_action(
        &mut controller,
        "load_material_catalogue",
        json!({"path":good_path}),
    )
    .unwrap()["snapshot_sha256"]
        .clone();
    let attached_owner = lasercraft::session::SessionOwner::new().unwrap();
    let attached = attached_owner.client();
    let metadata = attached.metadata();
    assert!(
        attached
            .action("load_material_catalogue", json!({"path":good_path}), false)
            .ok
    );
    for invalid_id in [Value::Null, json!("17"), json!(-1)] {
        let mut bad = good.clone();
        bad.materials[0].raw_detail["machineParas"][0]["id"] = invalid_id.clone();
        assert!(good_cache.replace(&bad).is_err());
        assert_eq!(
            good_cache.load().unwrap().snapshot_sha256().unwrap(),
            digest
        );

        // Integrity alone is insufficient: this cache has a valid checksum for
        // an invalid snapshot and must still fail before controller replacement.
        let bad_path = tmp.path().join("cache/bad.json");
        fs::write(
            &bad_path,
            serde_json::to_vec(&json!({
                "format":1,"snapshot_sha256":bad.snapshot_sha256().unwrap(),"snapshot":bad
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(CatalogueCache::new(bad_path.clone()).load().is_err());
        assert_eq!(
            run_action(
                &mut controller,
                "load_material_catalogue",
                json!({"path":bad_path})
            )
            .unwrap_err()
            .code,
            "catalogue_load_error"
        );
        assert_eq!(
            run_action(&mut controller, "material_catalogue_status", json!({})).unwrap()["snapshot_sha256"],
            digest
        );
        let failed = attached.action("load_material_catalogue", json!({"path":bad_path}), false);
        assert_eq!(failed.code.as_deref(), Some("catalogue_load_error"));
        assert_eq!(
            attached
                .action("material_catalogue_status", json!({}), false)
                .result
                .unwrap()["snapshot_sha256"],
            digest
        );
        assert_eq!(attached.metadata(), metadata);

        let detail_path = tmp.path().join("detail/7.json");
        let mut response: Value = serde_json::from_slice(&fs::read(&detail_path).unwrap()).unwrap();
        response["data"]["machineParas"][0]["id"] = invalid_id;
        let bytes = serde_json::to_vec(&response).unwrap();
        fs::write(&detail_path, &bytes).unwrap();
        let manifest_path = tmp.path().join("manifest.json");
        let mut manifest: Value =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        manifest["details"]["7"]["sha256"] = json!(hash(&bytes));
        fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(import_snapshot(tmp.path()).is_err());
    }
}

#[test]
fn shared_actions_page_full_variants_and_preserve_loaded_snapshot_on_failure() {
    let tmp = TestDir::new();
    synthetic_snapshot(tmp.path());
    let mut catalogue = import_snapshot(tmp.path()).unwrap();
    // A large source detail stays in the cache but never enters action replies.
    catalogue.materials[0].raw_detail["description"] = json!("x".repeat(1_000_000));
    let path = tmp.path().join("cache/catalogue-v1.json");
    CatalogueCache::new(path.clone())
        .replace(&catalogue)
        .unwrap();
    let mut controller = Controller::new();
    assert_eq!(
        run_action(&mut controller, "material_catalogue_status", json!({})).unwrap()["loaded"],
        false
    );
    assert_eq!(
        run_action(&mut controller, "search_materials", json!({"limit":1}))
            .unwrap_err()
            .code,
        "catalogue_not_loaded"
    );
    let status = run_action(
        &mut controller,
        "load_material_catalogue",
        json!({"path":path}),
    )
    .unwrap();
    assert_eq!(status["loaded"], true);
    assert_eq!(
        status["snapshot_sha256"],
        catalogue.snapshot_sha256().unwrap()
    );
    assert_eq!(status["query"]["device"], "ZH009");
    assert_eq!(
        run_action(
            &mut controller,
            "search_materials",
            json!({"limit":1,"offset":0})
        )
        .unwrap()["materials"][0]["id"],
        7
    );
    let second = run_action(
        &mut controller,
        "search_materials",
        json!({"limit":1,"offset":1}),
    )
    .unwrap();
    assert_eq!(second["total"], 2);
    assert_eq!(second["materials"][0]["id"], 8);
    let filtered = run_action(
        &mut controller,
        "search_materials",
        json!({"limit":10,"laser_power_code":"10"}),
    )
    .unwrap();
    assert_eq!(filtered["total"], 1);
    assert_eq!(filtered["materials"][0]["id"], 7);
    let page = run_action(
        &mut controller,
        "material_recipes",
        json!({"material_id":7,"limit":2}),
    )
    .unwrap();
    assert_eq!(page["total"], 4);
    assert_eq!(page["recipes"][0]["id"], 17);
    assert_eq!(page["recipes"][1]["id"], 17);
    assert_ne!(page["recipes"][0]["key"], page["recipes"][1]["key"]);
    assert!(serde_json::to_vec(&page).unwrap().len() < 20_000);
    assert!(page["recipes"][0].get("raw").is_none());
    assert_eq!(
        run_action(
            &mut controller,
            "material_recipes",
            json!({"material_id":7,"limit":21})
        )
        .unwrap_err()
        .code,
        "invalid_arguments"
    );
    assert_eq!(
        run_action(
            &mut controller,
            "load_material_catalogue",
            json!({"path":tmp.path().join("missing")})
        )
        .unwrap_err()
        .code,
        "catalogue_load_error"
    );
    assert_eq!(
        run_action(&mut controller, "material_catalogue_status", json!({})).unwrap()["snapshot_sha256"],
        status["snapshot_sha256"]
    );
    catalogue.provenance.extension_version.push('x');
    CatalogueCache::new(path.clone())
        .replace(&catalogue)
        .unwrap();
    let replaced = run_action(
        &mut controller,
        "load_material_catalogue",
        json!({"path":path}),
    )
    .unwrap();
    assert_ne!(replaced["snapshot_sha256"], status["snapshot_sha256"]);
    assert_eq!(controller.document().shapes.len(), 0);
    assert!(!controller.can_undo());
}

#[test]
fn attached_catalogue_actions_share_state_without_document_revision() {
    let tmp = TestDir::new();
    synthetic_snapshot(tmp.path());
    let path = tmp.path().join("cache/catalogue-v1.json");
    CatalogueCache::new(path.clone())
        .replace(&import_snapshot(tmp.path()).unwrap())
        .unwrap();
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let before = handle.metadata();
    assert_eq!(
        handle
            .action("material_catalogue_status", json!({}), false)
            .result
            .unwrap()["loaded"],
        false
    );
    let loaded = handle.action("load_material_catalogue", json!({"path":path}), false);
    assert!(loaded.ok);
    let digest = loaded.result.as_ref().unwrap()["snapshot_sha256"].clone();
    assert_eq!(loaded.session, before);
    let failed = handle.action(
        "load_material_catalogue",
        json!({"path":tmp.path().join("missing")}),
        false,
    );
    assert_eq!(failed.code.as_deref(), Some("catalogue_load_error"));
    assert_eq!(
        handle
            .action("material_catalogue_status", json!({}), false)
            .result
            .unwrap()["snapshot_sha256"],
        digest
    );
    let page = handle.action(
        "material_recipes",
        json!({"material_id":7,"limit":2,"offset":2}),
        false,
    );
    assert!(page.ok);
    assert_eq!(page.result.unwrap()["recipes"].as_array().unwrap().len(), 2);
    assert_eq!(handle.metadata(), before);
}

#[test]
fn cli_stream_uses_the_shared_catalogue_actions() {
    let tmp = TestDir::new();
    synthetic_snapshot(tmp.path());
    let path = tmp.path().join("cache/catalogue-v1.json");
    CatalogueCache::new(path.clone())
        .replace(&import_snapshot(tmp.path()).unwrap())
        .unwrap();
    let commands = [
        json!({"action":"material_catalogue_status","arguments":{}}),
        json!({"action":"load_material_catalogue","arguments":{"path":path}}),
        json!({"action":"search_materials","arguments":{"limit":1,"offset":1}}),
        json!({"action":"material_recipes","arguments":{"material_id":7,"limit":2}}),
    ];
    let mut child = Command::new(env!("CARGO_BIN_EXE_lasercraft-cli"))
        .arg("stream")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        for command in &commands {
            writeln!(stdin, "{command}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let lines: Vec<Value> = output
        .stdout
        .split(|b| *b == b'\n')
        .filter(|b| !b.is_empty())
        .map(|b| serde_json::from_slice(b).unwrap())
        .collect();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0]["result"]["loaded"], false);
    let mut controller = Controller::new();
    for (index, command) in commands.into_iter().enumerate().skip(1) {
        let expected = run_action(
            &mut controller,
            command["action"].as_str().unwrap(),
            command["arguments"].clone(),
        )
        .unwrap();
        assert_eq!(lines[index]["result"], expected);
    }
}

#[test]
fn mcp_tool_calls_retain_catalogue_between_requests() {
    let tmp = TestDir::new();
    synthetic_snapshot(tmp.path());
    let path = tmp.path().join("cache/catalogue-v1.json");
    CatalogueCache::new(path.clone())
        .replace(&import_snapshot(tmp.path()).unwrap())
        .unwrap();
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized","params":{}}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"load_material_catalogue","arguments":{"path":path}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"material_recipes","arguments":{"material_id":7,"limit":1}}}),
    ];
    let mut child = Command::new(env!("CARGO_BIN_EXE_lasercraft-mcp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        for request in &requests {
            writeln!(stdin, "{request}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let lines: Vec<Value> = output
        .stdout
        .split(|b| *b == b'\n')
        .filter(|b| !b.is_empty())
        .map(|b| serde_json::from_slice(b).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[1]["result"]["structuredContent"]["loaded"], true);
    assert_eq!(lines[2]["result"]["structuredContent"]["total"], 4);
    assert_eq!(
        lines[1]["result"]["structuredContent"]["snapshot_sha256"],
        lines[2]["result"]["structuredContent"]["snapshot_sha256"]
    );
}

fn apply_fixture() -> (TestDir, Controller, Value) {
    let tmp = TestDir::new();
    synthetic_snapshot(tmp.path());
    let catalogue = import_snapshot(tmp.path()).unwrap();
    let path = tmp.path().join("cache/catalogue-v1.json");
    CatalogueCache::new(path.clone())
        .replace(&catalogue)
        .unwrap();
    let mut controller = Controller::new();
    let status = run_action(
        &mut controller,
        "load_material_catalogue",
        json!({"path":path}),
    )
    .unwrap();
    let key = catalogue.variants(7).unwrap()[0].key.clone();
    let args = json!({"targets":[{"kind":"shape","id":1}],"expected_catalogue_sha256":status["snapshot_sha256"],"recipe_key":key,"variant_id":17});
    (tmp, controller, args)
}

#[test]
fn apply_recipe_is_atomic_undoable_and_persists_without_cache() {
    let (_tmp, mut controller, mut args) = apply_fixture();
    let a = controller.add_rectangle(1.0, 1.0, 10.0, 10.0).unwrap();
    let b = controller.add_rectangle(20.0, 1.0, 10.0, 10.0).unwrap();
    assert_eq!((a, b), (1, 2));
    let before = controller.document().clone();
    args["targets"] = json!([{"kind":"shape","id":1},{"kind":"shape","id":999}]);
    assert!(run_action(&mut controller, "apply_material_recipe", args.clone()).is_err());
    assert_eq!(controller.document(), &before);
    args["targets"] =
        json!([{"kind":"shape","id":2},{"kind":"shape","id":1},{"kind":"shape","id":1}]);
    args["expected_catalogue_sha256"] = json!("0".repeat(64));
    assert!(run_action(&mut controller, "apply_material_recipe", args.clone()).is_err());
    assert_eq!(controller.document(), &before);
    args["expected_catalogue_sha256"] = json!(controller.material_catalogue().unwrap().1);
    let mut extra_key = args.clone();
    extra_key["recipe_key"]["unknown_member"] = json!(true);
    assert_eq!(
        run_action(&mut controller, "apply_material_recipe", extra_key)
            .unwrap_err()
            .code,
        "invalid_arguments"
    );
    let applied = run_action(&mut controller, "apply_material_recipe", args.clone()).unwrap();
    assert_eq!(applied["changed"], true);
    assert_eq!(applied["shape_ids"], json!([1, 2]));
    assert_eq!(controller.document().material_assignments().len(), 2);
    assert_eq!(
        controller
            .document()
            .processing_settings(1)
            .unwrap()
            .active_mode,
        ProcessingMode::Cut
    );
    assert_eq!(
        controller.document().processing_settings(1).unwrap().cut,
        ProcessSettings {
            power_percent: 90.0,
            speed_mm_s: 6.0,
            passes: 1,
            cut_options: Default::default(),
        }
    );
    assert_eq!(
        controller
            .document()
            .processing_settings(1)
            .unwrap()
            .score
            .power_percent,
        1.0
    );
    let saved = controller.json().unwrap();
    let reopened = Document::from_json(&saved).unwrap();
    assert_eq!(
        reopened.material_assignments(),
        controller.document().material_assignments()
    );
    let mut project_reopened = Controller::new();
    project_reopened
        .load_project_bytes(&controller.project_bytes().unwrap())
        .unwrap();
    assert_eq!(
        project_reopened.document().material_assignments(),
        controller.document().material_assignments()
    );
    assert_eq!(
        run_action(&mut controller, "apply_material_recipe", args.clone()).unwrap()["changed"],
        false
    );
    assert!(controller.undo());
    assert_eq!(controller.document(), &before);
    assert!(controller.redo());
    assert_eq!(controller.document().material_assignments().len(), 2);
    let old_hash = controller.document().material_assignments()[0]
        .catalogue_snapshot_sha256
        .clone();
    let mut changed = controller.material_catalogue().unwrap().0.clone();
    changed.provenance.extension_version.push('x');
    let path = _tmp.path().join("cache/new.json");
    CatalogueCache::new(path.clone()).replace(&changed).unwrap();
    run_action(
        &mut controller,
        "load_material_catalogue",
        json!({"path":path}),
    )
    .unwrap();
    assert!(run_action(&mut controller, "apply_material_recipe", args.clone()).is_err());
    assert_eq!(
        controller.document().material_assignments()[0].catalogue_snapshot_sha256,
        old_hash
    );
    args["expected_catalogue_sha256"] = json!(controller.material_catalogue().unwrap().1);
    assert_eq!(
        run_action(&mut controller, "apply_material_recipe", args).unwrap()["changed"],
        true
    );
    assert!(controller.undo());
    assert_eq!(
        controller.document().material_assignments()[0].catalogue_snapshot_sha256,
        old_hash
    );
}

#[test]
fn manual_edits_and_composition_keep_only_current_mode_attribution() {
    let (_tmp, mut controller, mut args) = apply_fixture();
    let a = controller.add_rectangle(1.0, 1.0, 10.0, 10.0).unwrap();
    args["targets"] = json!([{"kind":"shape","id":a}]);
    run_action(&mut controller, "apply_material_recipe", args).unwrap();
    assert!(
        controller
            .set_processing_mode(a, ProcessingMode::Score)
            .unwrap()
    );
    assert_eq!(controller.document().material_assignments().len(), 1);
    assert!(
        controller
            .set_process_settings(
                a,
                ProcessingMode::Score,
                ProcessSettings {
                    power_percent: 2.0,
                    speed_mm_s: 20.0,
                    passes: 1,
                    cut_options: Default::default(),
                }
            )
            .unwrap()
    );
    assert_eq!(controller.document().material_assignments().len(), 1);
    let duplicate = controller
        .duplicate_targets(&[SelectionTarget::Shape { id: a }])
        .unwrap();
    let b = duplicate.shape_ids[0];
    assert_eq!(controller.document().material_assignments().len(), 2);
    controller
        .delete_targets(&[SelectionTarget::Shape { id: b }])
        .unwrap();
    assert_eq!(controller.document().material_assignments().len(), 1);
    assert!(
        controller
            .set_process_settings(
                a,
                ProcessingMode::Cut,
                ProcessSettings {
                    power_percent: 80.0,
                    speed_mm_s: 6.0,
                    passes: 1,
                    cut_options: Default::default(),
                }
            )
            .unwrap()
    );
    assert!(controller.document().material_assignments().is_empty());
}

#[test]
fn provenance_survives_default_scalar_normalization() {
    let tmp = TestDir::new();
    synthetic_snapshot(tmp.path());
    let mut catalogue = import_snapshot(tmp.path()).unwrap();
    let row = &mut catalogue.materials[1].raw_detail["machineParas"][0];
    row["power"] = json!(1);
    row["speed"] = json!(20);
    let key = catalogue.variants(8).unwrap()[0].key.clone();
    let path = tmp.path().join("cache/catalogue-v1.json");
    CatalogueCache::new(path.clone())
        .replace(&catalogue)
        .unwrap();
    let mut controller = Controller::new();
    let status = run_action(
        &mut controller,
        "load_material_catalogue",
        json!({"path":path}),
    )
    .unwrap();
    let id = controller.add_rectangle(1.0, 1.0, 10.0, 10.0).unwrap();
    let before = controller.document().clone();
    let applied = run_action(
        &mut controller,
        "apply_material_recipe",
        json!({"targets":[{"kind":"shape","id":id}],
        "expected_catalogue_sha256":status["snapshot_sha256"],"recipe_key":key,"variant_id":20}),
    )
    .unwrap();
    assert_eq!(applied["changed"], true);
    assert_eq!(controller.document().processing_settings.len(), 1);
    assert_eq!(controller.document().material_assignments().len(), 1);
    assert_eq!(
        Document::from_json(&controller.json().unwrap())
            .unwrap()
            .material_assignments()
            .len(),
        1
    );
    assert!(controller.undo());
    assert_eq!(controller.document(), &before);
}

#[test]
fn group_manual_edit_clears_only_changed_mode_across_leaves() {
    let (_tmp, mut controller, mut args) = apply_fixture();
    let a = controller.add_rectangle(1.0, 1.0, 10.0, 10.0).unwrap();
    let b = controller.add_rectangle(20.0, 1.0, 10.0, 10.0).unwrap();
    args["targets"] = json!([{"kind":"shape","id":a},{"kind":"shape","id":b}]);
    run_action(&mut controller, "apply_material_recipe", args).unwrap();
    let group = controller
        .group_targets(&[
            SelectionTarget::Shape { id: a },
            SelectionTarget::Shape { id: b },
        ])
        .unwrap();
    assert_eq!(controller.document().material_assignments().len(), 2);
    assert!(
        controller
            .translate_targets(&[SelectionTarget::Group { id: group.group_id }], 1.0, 1.0)
            .unwrap()
    );
    assert_eq!(controller.document().material_assignments().len(), 2);
    assert!(
        controller
            .set_targets_processing_mode(
                &[SelectionTarget::Group { id: group.group_id }],
                ProcessingMode::Score
            )
            .unwrap()
    );
    assert_eq!(controller.document().material_assignments().len(), 2);
    assert!(
        controller
            .set_targets_process_settings(
                &[SelectionTarget::Group { id: group.group_id }],
                ProcessingMode::Cut,
                ProcessSettings {
                    power_percent: 80.0,
                    speed_mm_s: 6.0,
                    passes: 1,
                    cut_options: Default::default(),
                }
            )
            .unwrap()
    );
    assert!(controller.document().material_assignments().is_empty());
    assert!(controller.undo());
    assert_eq!(controller.document().material_assignments().len(), 2);
}

#[test]
fn mixed_bitmap_target_rejects_entire_recipe_transaction() {
    let (_tmp, mut controller, mut args) = apply_fixture();
    let vector = controller.add_rectangle(1.0, 1.0, 10.0, 10.0).unwrap();
    let bitmap = controller
        .import_bitmap(
            include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
            lasercraft::raster::BitmapImportOptions::default(),
        )
        .unwrap()
        .id;
    let before = controller.document().clone();
    let selection = controller.vector_state();
    args["targets"] = json!([{"kind":"shape","id":vector},{"kind":"shape","id":bitmap}]);
    assert!(run_action(&mut controller, "apply_material_recipe", args).is_err());
    assert_eq!(controller.document(), &before);
    assert_eq!(controller.vector_state(), selection);
    assert!(controller.document().material_assignments().is_empty());
}

#[test]
fn unsupported_and_ambiguous_variants_never_apply() {
    let (tmp, mut controller, mut args) = apply_fixture();
    controller.add_rectangle(1.0, 1.0, 10.0, 10.0).unwrap();
    let before = controller.document().clone();
    let catalogue = controller.material_catalogue().unwrap().0.clone();
    args["recipe_key"] = json!(catalogue.variants(7).unwrap()[1].key);
    assert!(run_action(&mut controller, "apply_material_recipe", args.clone()).is_err());
    assert_eq!(controller.document(), &before);
    let mut duplicate = catalogue.clone();
    let row = duplicate.materials[0].raw_detail["machineParas"][0].clone();
    duplicate.materials[0].raw_detail["machineParas"]
        .as_array_mut()
        .unwrap()
        .push(row);
    duplicate.provenance.recipe_count += 1;
    let path = tmp.path().join("cache/duplicate.json");
    CatalogueCache::new(path.clone())
        .replace(&duplicate)
        .unwrap();
    let status = run_action(
        &mut controller,
        "load_material_catalogue",
        json!({"path":path}),
    )
    .unwrap();
    args["expected_catalogue_sha256"] = status["snapshot_sha256"].clone();
    args["recipe_key"] = json!(duplicate.variants(7).unwrap()[0].key);
    assert!(run_action(&mut controller, "apply_material_recipe", args).is_err());
    assert_eq!(controller.document(), &before);
}

#[test]
fn attached_apply_requires_document_guard_and_stales_prepared_candidate() {
    let (tmp, _controller, args) = apply_fixture();
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let path = tmp.path().join("cache/catalogue-v1.json");
    assert!(
        handle
            .action("load_material_catalogue", json!({"path":path}), false)
            .ok
    );
    let id = handle.add_rectangle(1.0, 1.0, 10.0, 10.0).unwrap();
    let before = handle.metadata();
    let context = lasercraft::job::PlanarJobContext {
        profile: lasercraft::job::PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: lasercraft::job::MaterialCategory::Wood,
        translation: lasercraft::score::PlanarTranslation::document_coordinates(),
        manual_distance_mm: Some(10.0),
    };
    let candidate = handle
        .prepare_upload(&before.document_id, before.revision, context)
        .unwrap();
    let mut stale = LiveRequest {
        action: "apply_material_recipe".into(),
        arguments: args.clone(),
        expected_document_id: Some(before.document_id.clone()),
        expected_revision: Some(before.revision - 1),
        discard_document_id: None,
    };
    assert_eq!(
        handle.request(stale.clone()).code.as_deref(),
        Some("stale_revision")
    );
    stale.expected_revision = Some(before.revision);
    let applied = handle.request(stale);
    assert!(applied.ok);
    assert_eq!(applied.result.unwrap()["changed"], true);
    assert_eq!(applied.session.revision, before.revision + 1);
    assert!(applied.session.dirty);
    assert_eq!(handle.document().material_assignments()[0].shape_id, id);
    assert_eq!(
        handle
            .prepare_upload(&before.document_id, before.revision, context)
            .unwrap_err()
            .code,
        "stale_revision"
    );
    let begin = handle.request(LiveRequest { action:"begin_upload".into(), arguments:json!({"candidate_id":candidate.candidate_id,"expected_connection_epoch":0,"completion_policy":"configure"}), expected_document_id:Some(before.document_id),expected_revision:Some(before.revision),discard_document_id:None });
    assert_eq!(begin.code.as_deref(), Some("stale_revision"));
}

#[test]
fn cli_and_mcp_apply_emit_identical_job_hashes() {
    let (tmp, _controller, args) = apply_fixture();
    let path = tmp.path().join("cache/catalogue-v1.json");
    let context = lasercraft::job::PlanarJobContext {
        profile: lasercraft::job::PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: lasercraft::job::MaterialCategory::Wood,
        translation: lasercraft::score::PlanarTranslation::document_coordinates(),
        manual_distance_mm: None,
    };
    let actions = [
        ("load_material_catalogue", json!({"path":path})),
        (
            "add_rectangle",
            json!({"x":1.0,"y":1.0,"width":10.0,"height":10.0}),
        ),
        ("apply_material_recipe", args),
        ("prepare_job", json!({"context":context})),
    ];
    let mut cli = Command::new(env!("CARGO_BIN_EXE_lasercraft-cli"))
        .arg("stream")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = cli.stdin.as_mut().unwrap();
        for (action, arguments) in &actions {
            writeln!(stdin, "{}", json!({"action":action,"arguments":arguments})).unwrap();
        }
    }
    let output = cli.wait_with_output().unwrap();
    assert!(output.status.success());
    let cli: Vec<Value> = output
        .stdout
        .split(|b| *b == b'\n')
        .filter(|b| !b.is_empty())
        .map(|b| serde_json::from_slice(b).unwrap())
        .collect();
    assert_eq!(cli.len(), 4);
    assert!(cli.iter().all(|result| result["ok"] == true));
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_lasercraft-mcp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = mcp.stdin.as_mut().unwrap();
        writeln!(stdin,"{}",json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}})).unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .unwrap();
        for (index, (name, arguments)) in actions.iter().enumerate() {
            writeln!(stdin,"{}",json!({"jsonrpc":"2.0","id":index+2,"method":"tools/call","params":{"name":name,"arguments":arguments}})).unwrap();
        }
    }
    let output = mcp.wait_with_output().unwrap();
    assert!(output.status.success());
    let mcp: Vec<Value> = output
        .stdout
        .split(|b| *b == b'\n')
        .filter(|b| !b.is_empty())
        .map(|b| serde_json::from_slice(b).unwrap())
        .collect();
    assert_eq!(mcp.len(), 5);
    for index in 0..4 {
        assert_eq!(
            mcp[index + 1]["result"]["structuredContent"],
            cli[index]["result"]
        );
    }
    assert!(cli[3]["result"]["summary"]["gcode_sha256"].is_string());
}

#[test]
fn m1_known_cutoff_metadata_is_preserved_with_alternatives_blocked() {
    let tmp = TestDir::new();
    synthetic_snapshot(tmp.path());
    let mut catalogue = import_snapshot(tmp.path()).unwrap();
    let row = &mut catalogue.materials[0].raw_detail["machineParas"][0];
    row["powerCutoffType"] = json!("FOLLOW_ACTUALLY_POWER");
    row["minPower"] = json!(0);
    let exact = key(
        7,
        "20",
        "LASER_PLANE",
        "VECTOR_CUTTING",
        Thickness::measured("3").unwrap(),
    );
    let supported = catalogue.resolve_exact(&exact, Some(17)).unwrap();
    assert!(supported.projection.settings.is_some());
    assert_eq!(
        supported.projection.excluded_by_device_projection,
        ["minPower", "powerCutoffType"]
    );
    assert_eq!(supported.raw["powerCutoffType"], "FOLLOW_ACTUALLY_POWER");
    for (field, value) in [
        ("powerCutoffType", json!("FIX_VALUE")),
        ("powerCutoffType", json!("UNKNOWN")),
        ("minPower", json!(1)),
        ("powerCutoffValue", json!(10)),
        ("powerCutoff", json!("FIX_VALUE")),
    ] {
        let mut alternative = catalogue.clone();
        alternative.materials[0].raw_detail["machineParas"][0][field] = value;
        let projected = alternative
            .resolve_exact(&exact, Some(17))
            .unwrap()
            .projection;
        assert!(projected.settings.is_none(), "{field}");
        assert!(projected.excluded_by_device_projection.is_empty());
    }
    let mut another_head = catalogue.clone();
    another_head.materials[0].raw_detail["machineParas"][0]["laserSource"]["code"] = json!("red");
    let mut another_key = exact;
    another_key.laser_source_code = Some("red".into());
    assert!(
        another_head
            .resolve_exact(&another_key, Some(17))
            .unwrap()
            .projection
            .settings
            .is_none()
    );
}

#[test]
fn private_snapshot_is_complete_when_available() {
    let default = Path::new("/tmp/lasercraft-catalogue-2026-10-10");
    let provided = std::env::var_os("LASERCRAFT_CATALOGUE_SNAPSHOT");
    let path = provided.as_deref().map(Path::new).unwrap_or(default);
    if !path.join("manifest.json").is_file() {
        assert!(
            provided.is_none(),
            "explicit catalogue snapshot path is missing"
        );
        return;
    }
    let catalogue = import_snapshot(path).unwrap();
    assert_eq!(catalogue.provenance.material_count, 1848);
    assert_eq!(catalogue.provenance.recipe_count, 5418);
    let birch = key(
        1137,
        "20",
        "LASER_PLANE",
        "VECTOR_CUTTING",
        Thickness::measured("3").unwrap(),
    );
    let cut = catalogue.resolve_exact(&birch, None).unwrap();
    assert_eq!(cut.id, 1087248);
    let settings = cut.projection.settings.unwrap();
    assert_eq!(
        (settings.power_percent, settings.speed_mm_s, settings.passes),
        (90.0, 6.0, 1)
    );
    assert!(cut.projection.active_unmodelled_fields.is_empty());
    assert_eq!(
        cut.projection.excluded_by_device_projection,
        ["minPower", "powerCutoffType"]
    );
    for (field, value) in [
        ("powerCutoffType", json!("FIX_VALUE")),
        ("powerCutoffType", json!("UNKNOWN")),
        ("minPower", json!(1)),
        ("powerCutoffValue", json!(10)),
        ("powerCutoff", json!("FIX_VALUE")),
    ] {
        let mut changed = catalogue.clone();
        let material = changed
            .materials
            .iter_mut()
            .find(|material| material.id == 1137)
            .unwrap();
        let row = material.raw_detail["machineParas"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|row| row["id"] == 1087248)
            .unwrap();
        row[field] = value;
        let alternative = changed.resolve_exact(&birch, Some(1087248)).unwrap();
        assert!(alternative.projection.settings.is_none(), "{field}");
        assert!(
            alternative
                .projection
                .excluded_by_device_projection
                .is_empty()
        );
    }
    assert_eq!(
        (&cut.raw["power"], &cut.raw["speed"], &cut.raw["repeat"]),
        (&json!(90), &json!(6), &json!(1))
    );
    let cutting_drop = catalogue
        .variants(3827)
        .unwrap()
        .into_iter()
        .find(|row| row.id == 1741865 && row.key.processing_type == "VECTOR_CUTTING")
        .unwrap();
    assert!(cutting_drop.projection.settings.is_none());
    assert!(
        cutting_drop
            .projection
            .active_unmodelled_fields
            .contains(&"cuttingDrop".into())
    );
    assert!(
        cutting_drop
            .projection
            .active_unmodelled_fields
            .contains(&"cuttingDropValue".into())
    );
    let z_layers = catalogue
        .variants(77)
        .unwrap()
        .into_iter()
        .find(|row| row.id == 1432396 && row.key.processing_type == "VECTOR_CUTTING")
        .unwrap();
    assert!(z_layers.projection.settings.is_none());
    assert!(
        z_layers
            .projection
            .active_unmodelled_fields
            .contains(&"zLayers".into())
    );
    assert!(
        z_layers
            .projection
            .active_unmodelled_fields
            .contains(&"zDecline".into())
    );
    let tmp = TestDir::new();
    let cache = CatalogueCache::new(tmp.path().join("catalogue-v1.json"));
    cache.replace(&catalogue).unwrap();
    let reloaded = cache.load().unwrap();
    assert_eq!(
        reloaded.provenance.source_manifest_sha256,
        catalogue.provenance.source_manifest_sha256
    );
    assert_eq!(reloaded.provenance.recipe_count, 5418);
}

#[cfg(unix)]
#[test]
fn upload_candidate_freezes_active_recipe_attribution_and_attached_pages() {
    use lasercraft::{
        job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_planar_job},
        score::PlanarTranslation,
        session::SessionServer,
    };
    let (tmp, controller, mut args) = apply_fixture();
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let path = tmp.path().join("cache/catalogue-v1.json");
    assert!(
        handle
            .action("load_material_catalogue", json!({"path":path}), false)
            .ok
    );
    let mut ids = Vec::new();
    for index in 0..21 {
        ids.push(
            handle
                .add_rectangle(f64::from(index) * 12.0, 1.0, 10.0, 10.0)
                .unwrap(),
        );
    }
    args["targets"] = json!(
        ids.iter()
            .map(|id| json!({"kind":"shape","id":id}))
            .collect::<Vec<_>>()
    );
    assert!(handle.action("apply_material_recipe", args, false).ok);
    let meta = handle.metadata();
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: Some(10.0),
    };
    let candidate = handle
        .prepare_upload(&meta.document_id, meta.revision, context)
        .unwrap();
    let page = handle
        .get_upload_candidate_provenance(
            &candidate.candidate_id,
            &meta.document_id,
            meta.revision,
            0,
        )
        .unwrap();
    assert_eq!(page.attribution_count, 21);
    assert_eq!(page.entries.len(), 20);
    assert_eq!(page.next_offset, Some(20));
    assert_eq!(
        page.entries[0].applied_settings,
        ProcessSettings {
            power_percent: 90.0,
            speed_mm_s: 6.0,
            passes: 1,
            cut_options: Default::default(),
        }
    );
    let second = handle
        .get_upload_candidate_provenance(
            &candidate.candidate_id,
            &meta.document_id,
            meta.revision,
            20,
        )
        .unwrap();
    assert_eq!(second.entries.len(), 1);
    assert_eq!(second.next_offset, None);
    assert_eq!(second.attribution_sha256, page.attribution_sha256);
    let all: Vec<_> = page
        .entries
        .iter()
        .chain(&second.entries)
        .cloned()
        .collect();
    assert_eq!(all, handle.document().material_assignments());
    assert_eq!(
        all.iter().map(|entry| entry.shape_id).collect::<Vec<_>>(),
        ids
    );
    assert_eq!(
        hash(&serde_json::to_vec(&(1u32, &all)).unwrap()),
        page.attribution_sha256
    );
    let terminal = handle
        .get_upload_candidate_provenance(
            &candidate.candidate_id,
            &meta.document_id,
            meta.revision,
            21,
        )
        .unwrap();
    assert!(terminal.entries.is_empty());
    assert_eq!(terminal.next_offset, None);
    assert!(
        handle
            .get_upload_candidate_provenance(
                &candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                22
            )
            .is_err()
    );
    // Candidate hash is computed from its retained exact program, not a recipe label.
    let compiled = prepare_planar_job(&handle.document(), context).unwrap();
    assert!(compiled.gcode.contains("S900F360"));
    assert_eq!(hash(compiled.gcode.as_bytes()), candidate.gcode_sha256);
    let mut changed = controller.material_catalogue().unwrap().0.clone();
    changed.provenance.extension_version.push('x');
    let replacement = tmp.path().join("replacement.json");
    CatalogueCache::new(replacement.clone())
        .replace(&changed)
        .unwrap();
    assert!(
        handle
            .action(
                "load_material_catalogue",
                json!({"path":replacement}),
                false
            )
            .ok
    );
    fs::remove_file(path).unwrap();
    fs::remove_file(replacement).unwrap();
    assert_eq!(
        handle
            .get_upload_candidate_provenance(
                &candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                0
            )
            .unwrap(),
        page
    );
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let valid = json!({"action":"get_upload_candidate_provenance","arguments":{"candidate_id":candidate.candidate_id,"offset":0},"expected_document_id":meta.document_id,"expected_revision":meta.revision});
    let mut requests = vec![valid.clone()];
    for arguments in [
        json!({"candidate_id":candidate.candidate_id,"offset":-1}),
        json!({"candidate_id":candidate.candidate_id,"offset":0,"entries":[]}),
        json!({"candidate_id":candidate.candidate_id,"offset":22}),
        json!({"candidate_id":"stale","offset":0}),
    ] {
        let mut request = valid.clone();
        request["arguments"] = arguments;
        requests.push(request);
    }
    for (field, value) in [
        ("expected_document_id", json!("wrong-source")),
        ("expected_revision", json!(meta.revision + 1)),
        ("discard_document_id", json!(meta.document_id)),
    ] {
        let mut request = valid.clone();
        request[field] = value;
        requests.push(request);
    }
    let mut missing_source = valid.clone();
    missing_source
        .as_object_mut()
        .unwrap()
        .remove("expected_document_id");
    requests.push(missing_source);
    let invoke = |binary: &str, argv: &[&str], messages: &[Value]| {
        let mut child = Command::new(binary)
            .args(argv)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        for message in messages {
            writeln!(input, "{message}").unwrap();
        }
        drop(input);
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    let cli = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "stream"],
        &requests,
    );
    assert_eq!(cli[0]["result"], json!(page));
    for reply in &cli[1..] {
        assert_eq!(reply["ok"], false);
    }
    let mcp = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"recipe-candidate-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_upload_candidate_provenance","arguments":{"candidate_id":candidate.candidate_id,"offset":0,"expected_document_id":meta.document_id,"expected_revision":meta.revision}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_upload_candidate_provenance","arguments":{"candidate_id":candidate.candidate_id,"offset":0,"entries":[]}}}),
        ],
    );
    let tool = mcp[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "get_upload_candidate_provenance")
        .unwrap();
    assert_eq!(tool["annotations"]["readOnlyHint"], true);
    assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    for field in [
        "candidate_id",
        "offset",
        "expected_document_id",
        "expected_revision",
    ] {
        assert!(
            tool["inputSchema"]["required"]
                .as_array()
                .unwrap()
                .contains(&json!(field))
        );
    }
    assert_eq!(tool["inputSchema"]["properties"]["offset"]["minimum"], 0);
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["result"],
        cli[0]["result"]
    );
    assert!(mcp[3].get("error").is_some() || mcp[3]["result"]["isError"] == true);
    assert_eq!(handle.metadata(), meta);
    assert!(
        handle
            .action(
                "set_processing_mode",
                json!({"id":ids[0],"mode":"score"}),
                false
            )
            .ok
    );
    assert!(
        handle
            .get_upload_candidate_provenance(
                &candidate.candidate_id,
                &meta.document_id,
                meta.revision,
                0
            )
            .is_err()
    );
    let meta = handle.metadata();
    let next = handle
        .prepare_upload(&meta.document_id, meta.revision, context)
        .unwrap();
    let inactive = handle
        .get_upload_candidate_provenance(&next.candidate_id, &meta.document_id, meta.revision, 0)
        .unwrap();
    assert_eq!(inactive.attribution_count, 20);
    assert!(
        !inactive
            .entries
            .iter()
            .any(|entry| entry.shape_id == ids[0])
    );
    assert!(handle.action("set_process_settings", json!({"id":ids[1],"mode":"cut","settings":{"power_percent":50.0,"speed_mm_s":6.0,"passes":1}}), false).ok);
    let meta = handle.metadata();
    let next = handle
        .prepare_upload(&meta.document_id, meta.revision, context)
        .unwrap();
    assert_eq!(
        handle
            .get_upload_candidate_provenance(
                &next.candidate_id,
                &meta.document_id,
                meta.revision,
                0
            )
            .unwrap()
            .attribution_count,
        19
    );
}

#[test]
fn category_search_filters_before_paging_and_keeps_full_taxonomy() {
    let tmp = TestDir::new();
    synthetic_snapshot(tmp.path());
    let mut catalogue = import_snapshot(tmp.path()).unwrap();
    catalogue.materials[0].raw_list["categoryCode"] = json!("Metal");
    catalogue.materials[0].raw_list["secondCategoryCode"] = json!("BRASS");
    catalogue.materials[1].raw_list["categoryCode"] = json!("Wood");
    catalogue.materials[1].raw_list["secondCategoryCode"] = json!("PLYWOOD");
    let path = tmp.path().join("categories.json");
    CatalogueCache::new(path.clone())
        .replace(&catalogue)
        .unwrap();
    let mut controller = Controller::new();
    run_action(
        &mut controller,
        "load_material_catalogue",
        json!({"path":path}),
    )
    .unwrap();
    let page = run_action(
        &mut controller,
        "search_materials",
        json!({
            "limit":1,"category_code":"Wood","subcategory_code":"PLYWOOD"
        }),
    )
    .unwrap();
    assert_eq!(page["total"], 1);
    assert_eq!(page["materials"][0]["id"], 8);
    assert_eq!(
        page["categories"],
        json!([
            {"code":"Metal","label":"Metal","subcategories":[{"code":"BRASS","label":"Brass"}]},
            {"code":"Wood","label":"Wood","subcategories":[{"code":"PLYWOOD","label":"Plywood"}]}
        ])
    );
    let empty = run_action(
        &mut controller,
        "search_materials",
        json!({
            "limit":1,"category_code":"Metal","subcategory_code":"PLYWOOD"
        }),
    )
    .unwrap();
    assert_eq!(empty["total"], 0);
    assert_eq!(empty["categories"], page["categories"]);
    assert!(
        run_action(
            &mut controller,
            "search_materials",
            json!({"limit":1,"category_code":""})
        )
        .is_err()
    );
}

const BIRCH_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/material-context/birch1137.json"
);
const STARTER_FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/crates/model/assets/materials/starter-m1-ultra-20w.json"
);

#[test]
fn material_load_accepts_bare_exports_such_as_the_tracked_fixture() {
    // The fixture is one record cut from a 1848-material capture: its counts are
    // corrected to the records present and it no longer claims the whole query.
    let fixture = CatalogueCache::new(BIRCH_FIXTURE.into()).load().unwrap();
    assert_eq!(fixture.materials.len(), 1);
    assert_eq!(fixture.provenance.material_count, 1);
    assert_eq!(fixture.provenance.recipe_count, 10);
    assert!(!fixture.provenance.complete_for_query);
    let mut controller = Controller::new();
    let loaded = run_action(
        &mut controller,
        "load_material_catalogue",
        json!({"path":BIRCH_FIXTURE}),
    )
    .unwrap();
    assert_eq!(loaded["material_count"], 1);
    assert_eq!(
        loaded["snapshot_sha256"],
        fixture.snapshot_sha256().unwrap()
    );
    // The checksummed cache envelope still loads, and a damaged one is still refused.
    let tmp = TestDir::new();
    let cache = tmp.path().join("cache.json");
    CatalogueCache::new(cache.clone())
        .replace(&fixture)
        .unwrap();
    assert_eq!(
        CatalogueCache::new(cache.clone())
            .load()
            .unwrap()
            .snapshot_sha256()
            .unwrap(),
        fixture.snapshot_sha256().unwrap()
    );
    let mut envelope: Value = serde_json::from_slice(&fs::read(&cache).unwrap()).unwrap();
    envelope["snapshot"]["materials"][0]["raw_detail"]["machineParas"][6]["power"] = json!(100);
    fs::write(&cache, serde_json::to_vec(&envelope).unwrap()).unwrap();
    assert!(CatalogueCache::new(cache).load().is_err());
    // A bare export is validated like any cache: a record without an ID is refused.
    let mut broken: Value =
        serde_json::from_str(&fs::read_to_string(BIRCH_FIXTURE).unwrap()).unwrap();
    broken["materials"][0]["raw_detail"]["machineParas"][0]
        .as_object_mut()
        .unwrap()
        .remove("id");
    let broken_path = tmp.path().join("broken.json");
    fs::write(&broken_path, serde_json::to_vec(&broken).unwrap()).unwrap();
    assert!(CatalogueCache::new(broken_path).load().is_err());
    // The bundled starter file is itself a loadable export.
    let starter = CatalogueCache::new(STARTER_FILE.into()).load().unwrap();
    assert_eq!(
        starter.snapshot_sha256().unwrap(),
        lasercraft::material_catalogue::starter_catalogue()
            .unwrap()
            .snapshot_sha256()
            .unwrap()
    );
}

#[test]
fn starter_set_applies_m1_ultra_20w_recipes_with_recorded_sources() {
    use lasercraft::material_context::{
        ApplyCanvasMaterial, MaterialChoice, ProfileOrigin, project_context,
    };
    use lasercraft::output::OutputScope;
    let starter = lasercraft::material_catalogue::starter_catalogue().unwrap();
    let digest = starter.snapshot_sha256().unwrap();
    assert!(starter.provenance.complete_for_query);
    // Birch is the captured xTool record, unchanged.
    let fixture: Value = serde_json::from_str(&fs::read_to_string(BIRCH_FIXTURE).unwrap()).unwrap();
    assert_eq!(
        serde_json::to_value(starter.material(1137).unwrap()).unwrap(),
        fixture["materials"][0]
    );
    // (id, Score power/speed, Fill power/speed, Cut power/speed/passes)
    let expected = [
        (1137, (50., 75.), (40., 200.), (90., 6., 1)),
        (900001, (50., 75.), (40., 200.), (100., 4., 1)),
        (900002, (30., 75.), (30., 200.), (100., 4., 1)),
        (900003, (10., 100.), (15., 200.), (30., 20., 1)),
    ];
    let ids: Vec<i64> = starter.materials.iter().map(|m| m.id).collect();
    assert_eq!(ids, expected.map(|row| row.0));
    let sources = &starter.provenance.request["sources"];
    for (id, score, fill, cut) in expected {
        let record = starter.material(id).unwrap();
        assert!(
            sources[id.to_string()]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
            "material {id} has no recorded source"
        );
        if id != 1137 {
            // Lasercraft's own estimates never claim to be xTool records.
            assert_eq!(record.raw_detail["channel"], "lasercraft");
            assert!(
                record.raw_detail["name"]["en"]
                    .as_str()
                    .unwrap()
                    .ends_with("(estimated settings)")
            );
            assert!(
                sources[id.to_string()]
                    .as_str()
                    .unwrap()
                    .starts_with("Estimated")
            );
            assert_eq!(
                record.source_detail_sha256,
                hash(&serde_json::to_vec(&record.raw_detail).unwrap())
            );
            assert_eq!(
                record.source_list_sha256,
                hash(&serde_json::to_vec(&record.raw_list).unwrap())
            );
        }
        let context = project_context(
            &starter,
            &digest,
            &ApplyCanvasMaterial {
                scope: OutputScope::PRIMARY,
                material_choice: MaterialChoice::Catalogue { material_id: id },
                explicit_variants: Vec::new(),
                laser_power_code: None,
                expected_catalogue_sha256: Some(digest.clone()),
                expected_selection_epoch: 0,
                expected_context_fingerprint: String::new(),
            },
            None,
        )
        .unwrap_or_else(|error| panic!("material {id}: {error}"));
        let defaults = context.defaults.unwrap();
        for origin in [
            &defaults.score.origin,
            &defaults.fill.origin,
            &defaults.cut.origin,
        ] {
            let ProfileOrigin::OfficialRecipe { provenance } = origin else {
                panic!("material {id} did not apply a recipe");
            };
            assert_eq!(provenance.recipe_key.laser_power_code, "20");
            assert_eq!(provenance.recipe_key.device_code, "ZH009");
        }
        let s = defaults.score.settings;
        let f = &defaults.fill.settings;
        let c = defaults.cut.settings;
        assert_eq!(
            (s.power_percent, s.speed_mm_s),
            score,
            "material {id} Score"
        );
        assert_eq!((f.power_percent, f.speed_mm_s), fill, "material {id} Fill");
        assert_eq!(
            (c.power_percent, c.speed_mm_s, c.passes),
            cut,
            "material {id} Cut"
        );
    }
}
