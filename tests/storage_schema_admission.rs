use lasercraft::application_storage::{SavedWorkspace, save_workspace, saved_workspace};
use rusqlite::Connection;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
fn schema(path: &Path) -> serde_json::Value {
    let connection = Connection::open(path).unwrap();
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    let tables: Vec<(String, String)> = connection
        .prepare("SELECT name, sql FROM sqlite_master WHERE type='table' ORDER BY name")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    json!({"user_version":version,"tables":tables})
}
fn exercise(label: &str, initial_sql: &str) {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/reliability/storage-schema-admission")
        .join(format!("{label}-{:032x}", rand::random::<u128>()));
    std::fs::create_dir_all(&directory).unwrap();
    let database = directory.join("library.sqlite3");
    let connection = Connection::open(&database).unwrap();
    connection.execute_batch(initial_sql).unwrap();
    drop(connection);
    let before = std::fs::read(&database).unwrap();
    std::fs::write(directory.join("before.sqlite3"), &before).unwrap();
    let before_schema = schema(&database);
    let project = std::env::temp_dir().join("synthetic/requested.lcraft");
    let project = project.to_str().unwrap().to_owned();
    let requested = SavedWorkspace {
        paths: vec![project.clone()],
        active_path: Some(project),
        ..Default::default()
    };
    let saved = save_workspace(&database, &requested).map_err(|e| e.to_string());
    let loaded = saved_workspace(&database).map_err(|e| e.to_string());
    let after = std::fs::read(&database).unwrap();
    std::fs::write(directory.join("after.sqlite3"), &after).unwrap();
    let valid = directory.join("valid-next.sqlite3");
    save_workspace(&valid, &requested).unwrap();
    assert_eq!(saved_workspace(&valid).unwrap(), requested);
    let receipt = json!({"case":label,"initial_sql":initial_sql,"save_result":saved,"read_result":loaded,"before_sha256":format!("{:x}",Sha256::digest(&before)),"after_sha256":format!("{:x}",Sha256::digest(&after)),"bytes_unchanged":before==after,"before_schema":before_schema,"after_schema":schema(&database),"next_valid_store_round_trip":true});
    std::fs::write(
        directory.join("receipt.json"),
        serde_json::to_vec_pretty(&receipt).unwrap(),
    )
    .unwrap();
    eprintln!("Schema admission evidence: {}", directory.display());
    assert!(
        saved.is_err(),
        "invalid application schema must refuse before mutation: {receipt}"
    );
    assert!(
        loaded.is_err(),
        "invalid application schema must refuse reads: {receipt}"
    );
    assert_eq!(before, after, "refused input must remain unchanged");
}
#[test]
fn public_workspace_save_refuses_nonempty_foreign_version_zero() {
    exercise(
        "foreign-v0",
        "CREATE TABLE unrelated_business(value TEXT); INSERT INTO unrelated_business VALUES ('preserve'); PRAGMA user_version=0;",
    );
}
#[test]
fn public_workspace_save_refuses_incomplete_declared_version_one() {
    exercise(
        "partial-v1",
        "CREATE TABLE settings(key TEXT PRIMARY KEY,value BLOB NOT NULL); INSERT INTO settings VALUES ('foreign-key','preserve'); PRAGMA user_version=1;",
    );
}

#[test]
fn public_storage_refuses_schema_structure_variations_without_writes() {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/reliability/storage-schema-admission")
        .join(format!("structure-{:032x}", rand::random::<u128>()));
    std::fs::create_dir_all(&directory).unwrap();
    let cases = [
        ("missing-table", "DROP TABLE materials;"),
        (
            "wrong-column",
            "ALTER TABLE materials RENAME COLUMN record TO payload;",
        ),
        (
            "wrong-type",
            "DROP TABLE materials; CREATE TABLE materials (id INTEGER PRIMARY KEY, record BLOB NOT NULL);",
        ),
        (
            "missing-primary-key",
            "DROP TABLE settings; CREATE TABLE settings (key TEXT, value BLOB NOT NULL);",
        ),
        (
            "missing-not-null",
            "DROP TABLE materials; CREATE TABLE materials (id INTEGER PRIMARY KEY, record TEXT);",
        ),
        (
            "missing-check",
            "DROP TABLE catalogue; CREATE TABLE catalogue (id INTEGER PRIMARY KEY, provenance TEXT NOT NULL, digest TEXT NOT NULL);",
        ),
        ("extra-table", "CREATE TABLE unrelated(value TEXT);"),
        (
            "extra-index",
            "CREATE INDEX extra_index ON materials(record);",
        ),
        (
            "extra-view",
            "CREATE VIEW extra_view AS SELECT key FROM settings;",
        ),
        (
            "extra-trigger",
            "CREATE TRIGGER extra_trigger BEFORE INSERT ON settings BEGIN SELECT 1; END;",
        ),
        (
            "external-equivalent-sql",
            "DROP TABLE materials; CREATE TABLE materials(id INTEGER PRIMARY KEY,record TEXT NOT NULL);",
        ),
    ];
    let mut receipts = Vec::new();
    for (name, sql) in cases {
        let database = directory.join(format!("{name}.sqlite3"));
        save_workspace(&database, &SavedWorkspace::default()).unwrap();
        let connection = Connection::open(&database).unwrap();
        connection.execute_batch(sql).unwrap();
        drop(connection);
        let before = std::fs::read(&database).unwrap();
        assert!(
            saved_workspace(&database)
                .unwrap_err()
                .to_string()
                .contains("schema structure"),
            "{name}"
        );
        assert!(
            save_workspace(&database, &SavedWorkspace::default())
                .unwrap_err()
                .to_string()
                .contains("schema structure"),
            "{name}"
        );
        assert!(
            lasercraft::application_storage::load_catalogue(&database).is_err(),
            "{name}"
        );
        assert_eq!(std::fs::read(&database).unwrap(), before, "{name}");
        receipts.push(json!({"case":name,"fixture_sql":sql,"refused_read_write_catalogue":true,"bytes_unchanged":true,"sha256":format!("{:x}",Sha256::digest(before))}));
    }
    std::fs::write(
        directory.join("receipt.json"),
        serde_json::to_vec_pretty(&receipts).unwrap(),
    )
    .unwrap();
    let valid = directory.join("valid-next.sqlite3");
    save_workspace(&valid, &SavedWorkspace::default()).unwrap();
    assert_eq!(saved_workspace(&valid).unwrap(), SavedWorkspace::default());
    assert!(
        lasercraft::application_storage::load_catalogue(&valid)
            .unwrap()
            .is_none()
    );
}

#[test]
fn unversioned_leftover_sqlite_sequence_is_not_an_empty_application_database() {
    exercise(
        "internal-v0",
        "CREATE TABLE abandoned(id INTEGER PRIMARY KEY AUTOINCREMENT); DROP TABLE abandoned; PRAGMA user_version=0;",
    );
}
