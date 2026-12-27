//! Durable application data. Documents and their user schemes remain in project files.
//! SQLite transactions keep settings and last accepted catalogue intact on failure.
mod firmware;
pub mod firmware_receipt;
mod job_times;
pub mod lease;
pub use firmware::{CachedFirmware, load_firmware, save_firmware};
pub use job_times::{
    JobTimeRecord, JobTimeRecorder, MAX_JOB_TIMES, job_time_history, record_job_time,
};

use crate::material_catalogue::{Catalogue, MaterialRecord};
use crate::recipe_library::RecipeLibrary;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};

/// The application database could not be read or written, or holds data this
/// version does not accept. Callers attach their own wire code.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Catalogue(#[from] crate::material_catalogue::CatalogError),
    #[error(transparent)]
    File(#[from] crate::io::FileError),
    #[error("{0}")]
    Invalid(String),
}
impl From<String> for StorageError {
    fn from(message: String) -> Self {
        Self::Invalid(message)
    }
}
impl From<&str> for StorageError {
    fn from(message: &str) -> Self {
        Self::Invalid(message.into())
    }
}

pub fn application_path() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(crate::platform::default_data_home)
        .map(|p| p.join("lasercraft/library.sqlite3"))
}
// Supported schema identity is the SQLite catalog produced by this initializer.
// No external tables, indexes, triggers, views or internal statistics/sequence
// objects are admitted. We do not rewrite equivalent-but-different external SQL.
const SCHEMA_SQL: &str = "CREATE TABLE settings (key TEXT PRIMARY KEY, value BLOB NOT NULL);
                CREATE TABLE catalogue (id INTEGER PRIMARY KEY CHECK(id=1), provenance TEXT NOT NULL, digest TEXT NOT NULL);
                CREATE TABLE materials (id INTEGER PRIMARY KEY, record TEXT NOT NULL);
                PRAGMA user_version=1;";
type SchemaObject = (String, String, String, Option<String>);

fn schema_objects(connection: &Connection) -> Result<Vec<SchemaObject>, StorageError> {
    // The supported format has four catalog entries, including its automatic
    // primary-key index. One extra row proves refusal; bound untrusted text too.
    let mut statement = connection.prepare(
        "SELECT type,
          CASE WHEN length(name)<=128 THEN name ELSE '' END,
          CASE WHEN length(tbl_name)<=128 THEN tbl_name ELSE '' END,
          CASE WHEN length(sql)<=4096 OR sql IS NULL THEN sql ELSE '' END
         FROM sqlite_schema LIMIT 5",
    )?;
    let mut objects = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<Vec<SchemaObject>, _>>()?;
    objects.sort();
    Ok(objects)
}

fn validate_schema(connection: &Connection) -> Result<(), StorageError> {
    static EXPECTED: std::sync::OnceLock<Result<Vec<SchemaObject>, String>> =
        std::sync::OnceLock::new();
    let expected = EXPECTED
        .get_or_init(|| {
            let reference = Connection::open_in_memory().map_err(|e| e.to_string())?;
            reference
                .execute_batch(SCHEMA_SQL)
                .map_err(|e| e.to_string())?;
            schema_objects(&reference).map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| StorageError::Invalid(e.clone()))?;
    if &schema_objects(connection)? != expected {
        return Err("Unsupported application database schema structure".into());
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    static INITIALIZATION_OBSERVED: std::cell::RefCell<Option<std::sync::Arc<std::sync::Barrier>>> = const { std::cell::RefCell::new(None) };
    static NEXT_TEMP_TRIGGER: std::cell::RefCell<Option<&'static str>> = const { std::cell::RefCell::new(None) };
}
// Faults run only after normal schema admission, on the actual public write
// connection. TEMP triggers cannot alter the persistent schema or later reads.
#[cfg(test)]
pub(crate) fn inject_next_temp_trigger(sql: &'static str) {
    assert!(sql.starts_with("CREATE TEMP TRIGGER "));
    NEXT_TEMP_TRIGGER.with(|hook| {
        assert!(hook.borrow_mut().replace(sql).is_none());
    });
}

fn open(path: &Path) -> Result<Connection, StorageError> {
    std::fs::create_dir_all(path.parent().ok_or("Database path has no parent")?)?;
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    let version: u32 = connection.pragma_query_value(None, "user_version", |r| r.get(0))?;
    match version {
        0 => {
            #[cfg(test)]
            INITIALIZATION_OBSERVED.with(|hook| {
                if let Some(barrier) = hook.borrow_mut().take() {
                    barrier.wait();
                }
            });
            // The optimistic version read above does not own initialization.
            // Serialize first-use writers, then re-read under that transaction:
            // another caller may have committed the schema while we waited.
            let tx =
                connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let current: u32 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
            match current {
                0 => {
                    if !schema_objects(&tx)?.is_empty() {
                        return Err("Unsupported nonempty unversioned application database".into());
                    }
                    tx.execute_batch(SCHEMA_SQL)?;
                }
                1 => validate_schema(&tx)?,
                _ => {
                    return Err(format!("Unsupported application database schema {current}").into());
                }
            }
            tx.commit()?;
        }
        1 => validate_schema(&connection)?,
        _ => return Err(format!("Unsupported application database schema {version}").into()),
    }
    #[cfg(test)]
    NEXT_TEMP_TRIGGER.with(|hook| {
        if let Some(sql) = hook.borrow_mut().take() {
            connection.execute_batch(sql)?;
        }
        Ok::<_, StorageError>(())
    })?;
    Ok(connection)
}
/// Largest stored application preference, in bytes.
pub(crate) const PREFERENCES_MAX_BYTES: usize = 64 * 1024;
pub(crate) fn setting(path: &Path) -> Result<Option<Vec<u8>>, StorageError> {
    let stored: Option<Option<Vec<u8>>> = open(path)?.query_row(
        "SELECT CASE WHEN length(value)<=?1 THEN value END FROM settings WHERE key='preferences'",
        [PREFERENCES_MAX_BYTES], |r| r.get(0)).optional()?;
    match stored {
        Some(None) => Err("Application preference exceeds size limit".into()),
        Some(Some(bytes)) => Ok(Some(bytes)),
        None => Ok(None),
    }
}
pub(crate) fn save_setting(path: &Path, bytes: &[u8]) -> Result<(), StorageError> {
    if bytes.len() > PREFERENCES_MAX_BYTES {
        return Err("Application preference exceeds size limit".into());
    }
    open(path)?.execute("INSERT INTO settings(key,value) VALUES('preferences',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [bytes])?;
    Ok(())
}
/// The normal device picker currently supports verified simulator connections only.
/// Store an endpoint, never credentials or live operation authority.
pub(crate) fn remembered_simulator(
    path: &Path,
) -> Result<Option<std::net::SocketAddr>, StorageError> {
    let value: Option<String> = open(path)?.query_row(
        "SELECT CAST(value AS TEXT) FROM settings WHERE key='remembered_simulator' AND length(value)<=64",
        [], |r| r.get(0)).optional()?;
    value
        .map(|value| {
            value
                .parse()
                .map_err(|_| "Invalid remembered simulator endpoint".into())
        })
        .transpose()
}
pub(crate) fn save_remembered_simulator(
    path: &Path,
    address: std::net::SocketAddr,
) -> Result<(), StorageError> {
    let mut connection = open(path)?;
    let tx = connection.transaction()?;
    tx.execute("INSERT INTO settings(key,value) VALUES('remembered_simulator',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [address.to_string()])?;
    tx.execute(
        "INSERT OR REPLACE INTO settings(key,value) VALUES('last_device_kind','simulator')",
        [],
    )?;
    Ok(tx.commit()?)
}
pub(crate) fn last_device_is_simulator(path: &Path) -> Result<bool, StorageError> {
    let kind: Option<String> = open(path)?
        .query_row(
            "SELECT CASE WHEN length(value)<=16 THEN CAST(value AS TEXT) ELSE 'invalid' END FROM settings WHERE key='last_device_kind'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    match kind.as_deref() {
        None | Some("guest") => Ok(false),
        Some("simulator") => Ok(true),
        _ => Err("Invalid remembered device kind".into()),
    }
}

/// Persisted guest trust contains no credentials or operation authority.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TrustedDevice {
    pub address: std::net::SocketAddr,
    pub leaf_sha256: String,
    pub timezone: String,
    pub expected_identity: crate::identity::ExpectedIdentity,
}
impl TrustedDevice {
    pub(crate) fn setup(&self) -> crate::device::GuestProfileSetup {
        crate::device::GuestProfileSetup {
            ip: self.address.ip(),
            port: self.address.port(),
            leaf_sha256: self.leaf_sha256.clone(),
            timezone: self.timezone.clone(),
            expected_identity: self.expected_identity.clone(),
        }
    }
}
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TrustedDevices {
    pub profiles: Vec<TrustedDevice>,
}
impl TrustedDevices {
    fn validate(&self) -> Result<(), StorageError> {
        if self.profiles.len() > 16 {
            return Err("Too many trusted devices".into());
        }
        let mut addresses = std::collections::HashSet::new();
        for profile in &self.profiles {
            profile
                .setup()
                .validate_enrolled()
                .map_err(|e| e.to_string())?;
            if !addresses.insert(profile.address) {
                return Err("Duplicate trusted device".into());
            }
        }
        Ok(())
    }
}
pub(crate) fn trusted_devices(path: &Path) -> Result<TrustedDevices, StorageError> {
    read_trusted_devices(&open(path)?)
}
fn read_trusted_devices(connection: &Connection) -> Result<TrustedDevices, StorageError> {
    let stored: Option<Option<Vec<u8>>> = connection.query_row(
        "SELECT CASE WHEN length(value)<=32768 THEN value END FROM settings WHERE key='trusted_devices_v1'",
        [], |row| row.get(0)).optional()?;
    let profiles: TrustedDevices = match stored {
        None => TrustedDevices::default(),
        Some(None) => return Err("Trusted devices exceed size limit".into()),
        Some(Some(bytes)) => {
            serde_json::from_slice(&bytes).map_err(|e| format!("Invalid trusted devices: {e}"))?
        }
    };
    profiles.validate()?;
    Ok(profiles)
}
pub(crate) fn save_trusted_device(path: &Path, profile: TrustedDevice) -> Result<(), StorageError> {
    let mut connection = open(path)?;
    let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut stored = read_trusted_devices(&tx)?;
    if let Some(old) = stored
        .profiles
        .iter()
        .find(|old| old.address == profile.address)
        && old.leaf_sha256 != profile.leaf_sha256
    {
        return Err("Remembered device certificate changed".into());
    }
    stored.profiles.retain(|old| old.address != profile.address);
    if stored.profiles.len() >= 16 {
        return Err("Trusted device limit reached".into());
    }
    stored.profiles.insert(0, profile);
    stored.validate()?;
    let bytes = serde_json::to_vec(&stored)?;
    tx.execute("INSERT INTO settings(key,value) VALUES('trusted_devices_v1',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [bytes])?;
    tx.execute(
        "INSERT OR REPLACE INTO settings(key,value) VALUES('last_device_kind','guest')",
        [],
    )?;
    Ok(tx.commit()?)
}

/// Most recently opened/saved projects; independent of document contents.
pub fn recent_projects(path: &Path) -> Result<Vec<String>, StorageError> {
    read_recent_projects(&open(path)?)
}
fn read_recent_projects(connection: &Connection) -> Result<Vec<String>, StorageError> {
    let bytes: Option<Vec<u8>> = connection
        .query_row(
            "SELECT value FROM settings WHERE key='recent_projects' AND length(value)<=65536",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let paths: Vec<String> = bytes
        .map(|bytes| serde_json::from_slice(&bytes))
        .transpose()?
        .unwrap_or_default();
    if paths.len() > 10
        || paths
            .iter()
            .any(|p| p.len() > 4096 || !Path::new(p).is_absolute())
    {
        return Err("Invalid recent project list".into());
    }
    Ok(paths)
}
pub fn remember_project(database: &Path, project: &str) -> Result<Vec<String>, StorageError> {
    let canonical = dunce::canonicalize(project)?;
    let path = canonical
        .to_str()
        .filter(|s| s.len() <= 4096)
        .ok_or("Invalid project path")?;
    let mut connection = open(database)?;
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut paths = read_recent_projects(&transaction)?;
    paths.retain(|old| old != path);
    paths.insert(0, path.to_owned());
    paths.truncate(10);
    let bytes = serde_json::to_vec(&paths)?;
    transaction.execute("INSERT INTO settings(key,value) VALUES('recent_projects',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [bytes])?;
    transaction.commit()?;
    Ok(paths)
}

/// Drops `project` from Recents, or every entry when it is `None`.
pub fn forget_projects(
    database: &Path,
    project: Option<&str>,
) -> Result<Vec<String>, StorageError> {
    let mut connection = open(database)?;
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut paths = read_recent_projects(&transaction)?;
    paths.retain(|old| project.is_some_and(|p| old.as_str() != p));
    let bytes = serde_json::to_vec(&paths)?;
    transaction.execute("INSERT INTO settings(key,value) VALUES('recent_projects',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [bytes])?;
    transaction.commit()?;
    Ok(paths)
}
/// A file inside a Cargo `target/` folder (test fixtures and run output),
/// which Recents leaves out.
pub fn is_build_output(project: &str) -> bool {
    Path::new(project)
        .ancestors()
        .any(|dir| dir.ends_with("target") && dir.with_file_name("Cargo.toml").is_file())
}

/// Saved file references only; never unsaved content or device authority.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedMarkedGeometry {
    pub document_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet_id: Option<u64>,
    pub path: String,
    pub document_sha256: String,
    pub geometry: crate::mark_area_recovery::RecoveryGeometry,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedWorkspace {
    pub paths: Vec<String>,
    pub active_path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marked_geometry: Vec<SavedMarkedGeometry>,
}
impl SavedWorkspace {
    pub(crate) fn validate(&self) -> Result<(), StorageError> {
        if self.paths.len() > 64
            || self
                .paths
                .iter()
                .any(|p| p.len() > 4096 || !Path::new(p).is_absolute())
            || self
                .active_path
                .as_ref()
                .is_some_and(|p| !self.paths.contains(p))
        {
            return Err("Invalid saved workspace".into());
        }
        if self.marked_geometry.len() > 64 {
            return Err("Too many saved marked projects".into());
        }
        let mut paths = std::collections::BTreeSet::new();
        for marked in &self.marked_geometry {
            if !self.paths.contains(&marked.path)
                || !paths.insert((&marked.path, marked.sheet_id))
                || marked.sheet_id == Some(0)
                || marked.document_id.len() > 256
                || marked.document_sha256.len() != 64
                || !marked
                    .document_sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit())
            {
                return Err("Invalid saved marked project".into());
            }
            crate::mark_area_recovery::validate(&marked.geometry).map_err(|e| e.to_string())?;
        }
        if serde_json::to_vec(self)?.len() > 2 * 1024 * 1024 {
            return Err("Saved workspace exceeds size limit".into());
        }
        Ok(())
    }
}
pub fn saved_workspace(database: &Path) -> Result<SavedWorkspace, StorageError> {
    let bytes: Option<Option<Vec<u8>>> = open(database)?
        .query_row(
            "SELECT CASE WHEN length(value)<=2097152 THEN value END FROM settings WHERE key='saved_workspace'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let bytes = bytes
        .map(|b| b.ok_or("Saved workspace exceeds size limit"))
        .transpose()?;
    let workspace: SavedWorkspace = bytes
        .map(|b| serde_json::from_slice(&b))
        .transpose()?
        .unwrap_or_default();
    workspace.validate()?;
    Ok(workspace)
}
pub fn save_workspace(database: &Path, workspace: &SavedWorkspace) -> Result<(), StorageError> {
    workspace.validate()?;
    let bytes = serde_json::to_vec(workspace)?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("Saved workspace exceeds size limit".into());
    }
    open(database)?.execute("INSERT INTO settings(key,value) VALUES('saved_workspace',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [bytes])?;
    Ok(())
}

pub fn load_catalogue(path: &Path) -> Result<Option<Catalogue>, StorageError> {
    let mut connection = open(path)?;
    let connection = connection.transaction()?;
    let (count, size): (u64, u64) = connection.query_row(
        "SELECT count(*), coalesce(sum(length(record)),0) FROM materials",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if count > 10_000 || size > 150_000_000 {
        return Err("Stored catalogue exceeds size limit".into());
    }
    let oversized: bool = connection.query_row("SELECT EXISTS(SELECT 1 FROM catalogue WHERE length(provenance)>2000000 OR length(digest)>64)", [], |r| r.get(0))?;
    if oversized {
        return Err("Stored catalogue metadata exceeds size limit".into());
    }
    let metadata: Option<(String, String)> = connection
        .query_row(
            "SELECT provenance,digest FROM catalogue WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((provenance, digest)) = metadata else {
        return Ok(None);
    };
    let mut statement = connection.prepare("SELECT record FROM materials ORDER BY id")?;
    let rows = statement.query_map([], |r| r.get::<_, String>(0))?;
    let mut materials = Vec::new();
    let mut total = 0usize;
    for row in rows {
        let row = row?;
        total += row.len();
        if materials.len() >= 10_000 || total > 150_000_000 {
            return Err("Stored catalogue exceeds size limit".into());
        }
        materials.push(serde_json::from_str::<MaterialRecord>(&row)?);
    }
    let catalogue = Catalogue {
        provenance: serde_json::from_str(&provenance)?,
        materials,
    };
    catalogue.validate()?;
    if catalogue.snapshot_sha256()? != digest {
        return Err("Stored catalogue checksum mismatch".into());
    }
    Ok(Some(catalogue))
}
pub fn save_catalogue(path: &Path, catalogue: &Catalogue) -> Result<(), StorageError> {
    catalogue.validate()?;
    let digest = catalogue.snapshot_sha256()?;
    let provenance = serde_json::to_string(&catalogue.provenance)?;
    let mut connection = open(path)?;
    let tx = connection.transaction()?;
    tx.execute("DELETE FROM materials", [])?;
    let mut total = 0usize;
    for material in &catalogue.materials {
        let record = serde_json::to_string(material)?;
        total += record.len();
        if total > 150_000_000 {
            return Err("Catalogue exceeds size limit".into());
        }
        tx.execute(
            "INSERT INTO materials(id,record) VALUES(?1,?2)",
            params![material.id, record],
        )?;
    }
    tx.execute("INSERT INTO catalogue(id,provenance,digest) VALUES(1,?1,?2) ON CONFLICT(id) DO UPDATE SET provenance=excluded.provenance,digest=excluded.digest", params![provenance,digest])?;
    Ok(tx.commit()?)
}

const RECENT_LIMIT: usize = 50;
#[derive(serde::Serialize, serde::Deserialize)]
struct RecentMaterials {
    catalogue: Catalogue,
    digest: String,
    /// Most recently viewed first; independent of the catalogue's sorted identity index.
    order: Vec<i64>,
}
/// Before anything is viewed, Recent holds the bundled starter set, so a fresh
/// install has materials to choose offline.
fn load_recent(path: &Path) -> Result<RecentMaterials, StorageError> {
    let stored: Option<Option<String>> = open(path)?
        .query_row(
            "SELECT CASE WHEN length(value)<=20000000 THEN CAST(value AS TEXT) END FROM settings WHERE key='recent_materials'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let Some(text) = stored else {
        return starter_recent();
    };
    let text = text.ok_or_else(|| "Recent materials exceed size limit".to_owned())?;
    if text.len() > 20_000_000 {
        return Err("Recent materials exceed size limit".into());
    }
    let recent: RecentMaterials = serde_json::from_str(&text)?;
    recent.catalogue.validate()?;
    if recent.catalogue.snapshot_sha256()? != recent.digest {
        return Err("Recent materials checksum mismatch".into());
    }
    let ids: std::collections::BTreeSet<_> = recent.order.iter().copied().collect();
    if recent.order.len() > RECENT_LIMIT
        || ids.len() != recent.order.len()
        || ids != recent.catalogue.materials.iter().map(|m| m.id).collect()
    {
        return Err("Invalid recent material history".into());
    }
    Ok(recent)
}
fn starter_recent() -> Result<RecentMaterials, StorageError> {
    let catalogue = crate::material_catalogue::starter_catalogue()?;
    Ok(RecentMaterials {
        digest: catalogue.snapshot_sha256()?,
        order: catalogue.materials.iter().map(|m| m.id).collect(),
        catalogue,
    })
}
pub(crate) fn load_recent_catalogue(path: &Path) -> Result<Catalogue, StorageError> {
    Ok(load_recent(path)?.catalogue)
}
pub(crate) fn recent_material_order(path: &Path) -> Result<Vec<i64>, StorageError> {
    Ok(load_recent(path)?.order)
}
pub(crate) fn remember_materials(
    path: &Path,
    incoming: Catalogue,
) -> Result<Catalogue, StorageError> {
    incoming.validate()?;
    if incoming.materials.len() != 1 {
        return Err("Select one material at a time".into());
    }
    let mut recent = load_recent(path)?;
    let record = incoming.materials[0].clone();
    recent.order.retain(|id| *id != record.id);
    recent.order.insert(0, record.id);
    recent.order.truncate(RECENT_LIMIT);
    recent
        .catalogue
        .materials
        .retain(|m| m.id != record.id && recent.order.contains(&m.id));
    recent.catalogue.materials.push(record);
    recent.catalogue.materials.sort_by_key(|m| m.id);
    recent.catalogue.provenance = incoming.provenance;
    recent.catalogue.provenance.complete_for_query = false;
    recent.catalogue.provenance.request =
        serde_json::json!({"scope":"recent_materials","limit":RECENT_LIMIT});
    // A recent collection has its own manifest, comprising the retained source-response hashes.
    // Do not attribute every retained record to the last fetched material's manifest.
    let manifest = serde_json::to_vec(
        &recent
            .catalogue
            .materials
            .iter()
            .map(|record| {
                (
                    record.id,
                    &record.source_list_sha256,
                    &record.source_detail_sha256,
                )
            })
            .collect::<Vec<_>>(),
    )?;
    {
        use sha2::Digest;
        recent.catalogue.provenance.source_manifest_sha256 =
            format!("{:x}", sha2::Sha256::digest(manifest));
    }
    recent.catalogue.provenance.material_count = recent.catalogue.materials.len();
    recent.catalogue.provenance.recipe_count = recent
        .catalogue
        .materials
        .iter()
        .map(|m| recent.catalogue.variants(m.id).map(|rows| rows.len()))
        .collect::<Result<Vec<_>, _>>()?
        .iter()
        .sum();
    recent.catalogue.validate()?;
    recent.digest = recent.catalogue.snapshot_sha256()?;
    let bytes = serde_json::to_vec(&recent)?;
    if bytes.len() > 20_000_000 {
        return Err("Recent materials exceed size limit".into());
    }
    open(path)?.execute("INSERT INTO settings(key,value) VALUES('recent_materials',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [bytes])?;
    Ok(recent.catalogue)
}

const EDITOR_DEFAULTS_MAX_BYTES: usize = 64 * 1024;
pub(crate) fn editor_defaults(path: &Path) -> Result<Option<Vec<u8>>, StorageError> {
    let stored: Option<Option<Vec<u8>>> = open(path)?.query_row(
        "SELECT CASE WHEN length(value)<=?1 THEN value END FROM settings WHERE key='editor_defaults'",
        [EDITOR_DEFAULTS_MAX_BYTES], |r| r.get(0)).optional()?;
    match stored {
        Some(None) => Err("Editor defaults exceed size limit".into()),
        Some(Some(bytes)) => Ok(Some(bytes)),
        None => Ok(None),
    }
}
pub(crate) fn save_editor_defaults(path: &Path, bytes: &[u8]) -> Result<(), StorageError> {
    if bytes.len() > EDITOR_DEFAULTS_MAX_BYTES {
        return Err("Editor defaults exceed size limit".into());
    }
    open(path)?.execute("INSERT INTO settings(key,value) VALUES('editor_defaults',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [bytes])?;
    Ok(())
}

/// The owner's recipes and favourites, stored as versioned JSON in one setting.
const RECIPES_MAX_BYTES: usize = 8 * 1024 * 1024;
pub(crate) fn recipe_library(path: &Path) -> Result<RecipeLibrary, StorageError> {
    let stored: Option<Option<Vec<u8>>> = open(path)?.query_row(
        "SELECT CASE WHEN length(value)<=?1 THEN value END FROM settings WHERE key='material_recipes'",
        [RECIPES_MAX_BYTES], |r| r.get(0)).optional()?;
    match stored {
        Some(None) => Err("Saved recipes exceed size limit".into()),
        Some(Some(bytes)) => Ok(RecipeLibrary::decode(&bytes).map_err(|e| e.to_string())?),
        None => Ok(RecipeLibrary::default()),
    }
}
/// One statement replaces the whole library, so a failed write keeps the old one.
pub(crate) fn save_recipe_library(
    path: &Path,
    library: &RecipeLibrary,
) -> Result<(), StorageError> {
    let bytes = library.encode();
    if bytes.len() > RECIPES_MAX_BYTES {
        return Err("Saved recipes exceed size limit".into());
    }
    open(path)?.execute("INSERT INTO settings(key,value) VALUES('material_recipes',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [bytes])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn temporary_write_fault_runs_after_schema_admission_and_next_call_recovers() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/reliability/storage-schema-admission")
            .join(format!("hook-{:032x}", rand::random::<u128>()));
        std::fs::create_dir_all(&directory).unwrap();
        let invalid = directory.join("invalid.sqlite3");
        Connection::open(&invalid)
            .unwrap()
            .execute_batch("CREATE TABLE foreign_data(value TEXT); PRAGMA user_version=1;")
            .unwrap();
        let before = std::fs::read(&invalid).unwrap();
        inject_next_temp_trigger(
            "CREATE TEMP TRIGGER refuse_workspace BEFORE INSERT ON main.settings BEGIN SELECT RAISE(ABORT,'injected admitted write failure'); END;",
        );
        assert!(
            save_workspace(&invalid, &SavedWorkspace::default())
                .unwrap_err()
                .to_string()
                .contains("schema structure")
        );
        assert_eq!(std::fs::read(&invalid).unwrap(), before);
        let valid = directory.join("valid.sqlite3");
        assert!(
            save_workspace(&valid, &SavedWorkspace::default())
                .unwrap_err()
                .to_string()
                .contains("injected admitted write failure")
        );
        save_workspace(&valid, &SavedWorkspace::default()).unwrap();
        assert_eq!(saved_workspace(&valid).unwrap(), SavedWorkspace::default());
        validate_schema(&Connection::open(&valid).unwrap()).unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn concurrent_first_workspace_saves_initialize_once_and_recover() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/reliability/storage-initialization")
            .join(format!("{:032x}", rand::random::<u128>()));
        std::fs::create_dir_all(&directory).unwrap();
        let db = directory.join("library.sqlite3");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let workers: Vec<_> = (0..2)
            .map(|id| {
                let db = db.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    INITIALIZATION_OBSERVED.with(|hook| *hook.borrow_mut() = Some(barrier));
                    let path = format!("/synthetic/project-{id}.lcraft");
                    let workspace = SavedWorkspace {
                        paths: vec![path.clone()],
                        active_path: Some(path),
                        ..Default::default()
                    };
                    save_workspace(&db, &workspace)
                })
            })
            .collect();
        let results: Vec<_> = workers
            .into_iter()
            .map(|w| w.join().unwrap().map_err(|e| e.to_string()))
            .collect();
        std::fs::write(
            directory.join("results.json"),
            serde_json::to_vec_pretty(&results).unwrap(),
        )
        .unwrap();
        eprintln!("Storage initialization evidence: {}", directory.display());
        assert!(results.iter().all(Result::is_ok), "{results:?}");
        let saved = saved_workspace(&db).unwrap();
        assert!(matches!(
            saved.paths[0].as_str(),
            "/synthetic/project-0.lcraft" | "/synthetic/project-1.lcraft"
        ));
        save_workspace(&db, &SavedWorkspace::default()).unwrap();
        assert_eq!(saved_workspace(&db).unwrap(), SavedWorkspace::default());
        let next = directory.join("next.lcraft");
        std::fs::write(&next, b"synthetic recent-file identity").unwrap();
        remember_project(&db, next.to_str().unwrap()).unwrap();
        assert_eq!(recent_projects(&db).unwrap(), vec![next.to_str().unwrap()]);
    }

    #[cfg(unix)]
    #[test]
    fn workspace_initialization_refuses_unknown_corrupt_and_partial_schema_atomically() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/reliability/storage-initialization")
            .join(format!("refusal-{:032x}", rand::random::<u128>()));
        std::fs::create_dir_all(&directory).unwrap();
        let db = directory.join("library.sqlite3");
        let connection = Connection::open(&db).unwrap();
        connection.execute_batch("CREATE TABLE sentinel(value TEXT); INSERT INTO sentinel VALUES ('preserve'); PRAGMA user_version=99;").unwrap();
        let bytes = std::fs::read(&db).unwrap();
        assert!(
            save_workspace(&db, &SavedWorkspace::default())
                .unwrap_err()
                .to_string()
                .contains("Unsupported application database schema 99")
        );
        assert!(saved_workspace(&db).is_err());
        assert_eq!(std::fs::read(&db).unwrap(), bytes);
        // An unversioned foreign/partial schema must not be silently adopted.
        connection
            .execute_batch("PRAGMA user_version=0; CREATE TABLE materials(foreign_value TEXT);")
            .unwrap();
        assert!(save_workspace(&db, &SavedWorkspace::default()).is_err());
        let version: u32 = connection
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, 0);
        let tables: Vec<String> = connection
            .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            tables,
            vec!["materials", "sentinel"],
            "failed CREATE sequence must roll back settings/catalogue"
        );
        assert_eq!(
            connection
                .query_row("SELECT value FROM sentinel", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "preserve"
        );
        drop(connection);
        let corrupt = directory.join("corrupt.sqlite3");
        let invalid = b"synthetic invalid database bytes";
        std::fs::write(&corrupt, invalid).unwrap();
        assert!(saved_workspace(&corrupt).is_err());
        assert!(save_workspace(&corrupt, &SavedWorkspace::default()).is_err());
        assert_eq!(std::fs::read(&corrupt).unwrap(), invalid);
        // Refusal affects only the supplied invalid store; a valid next store works.
        let valid = directory.join("valid.sqlite3");
        let workspace = SavedWorkspace {
            paths: vec!["/synthetic/recovered.lcraft".into()],
            active_path: Some("/synthetic/recovered.lcraft".into()),
            ..Default::default()
        };
        save_workspace(&valid, &workspace).unwrap();
        assert_eq!(saved_workspace(&valid).unwrap(), workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn saved_workspace_round_trip_bounds_and_empty_session() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/storage-tests")
            .join(format!("workspace-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let db = directory.join("library.sqlite3");
        let workspace = SavedWorkspace {
            paths: vec!["/saved/one.lcraft".into(), "/saved/two.lcraft".into()],
            active_path: Some("/saved/one.lcraft".into()),
            ..Default::default()
        };
        save_workspace(&db, &workspace).unwrap();
        assert_eq!(saved_workspace(&db).unwrap(), workspace);
        assert!(
            save_workspace(
                &db,
                &SavedWorkspace {
                    paths: vec!["relative.lcraft".into()],
                    active_path: None,
                    ..Default::default()
                }
            )
            .is_err()
        );
        assert_eq!(saved_workspace(&db).unwrap(), workspace);
        save_workspace(&db, &SavedWorkspace::default()).unwrap();
        assert_eq!(saved_workspace(&db).unwrap(), SavedWorkspace::default());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn workspace_refuses_malformed_and_oversized_persistence() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/storage-tests")
            .join(format!("invalid-workspace-{}", rand::random::<u64>()));
        let db = directory.join("library.sqlite3");
        let connection = open(&db).unwrap();
        for bytes in [
            b"{invalid".to_vec(),
            vec![b' '; 2 * 1024 * 1024 + 1],
            br#"{"paths":[],"active_path":null,"marked_geometry":[{"document_id":"doc","path":"/missing","document_sha256":"bad","geometry":{"version":1,"regions":[]}}]}"#.to_vec(),
        ] {
            connection.execute("INSERT OR REPLACE INTO settings(key,value) VALUES('saved_workspace',?1)", [bytes]).unwrap();
            assert!(saved_workspace(&db).is_err());
        }
        drop(connection);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn recent_projects_are_persistent_deduplicated_bounded_and_failure_preserves_them() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/storage-tests")
            .join(format!(
                "projects-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        std::fs::create_dir_all(&directory).unwrap();
        let db = directory.join("library.sqlite3");
        assert!(recent_projects(&db).unwrap().is_empty());
        for i in 0..12 {
            let file = directory.join(format!("project{i}.lcraft"));
            std::fs::write(&file, b"test").unwrap();
            remember_project(&db, file.to_str().unwrap()).unwrap();
        }
        let before = recent_projects(&db).unwrap();
        assert_eq!(before.len(), 10);
        assert!(before[0].ends_with("project11.lcraft"));
        let updated = remember_project(&db, &before[5]).unwrap();
        assert_eq!(updated.len(), 10);
        assert_eq!(updated[0], before[5]);
        assert_eq!(recent_projects(&db).unwrap(), updated);
        assert!(remember_project(&db, directory.join("missing.lcraft").to_str().unwrap()).is_err());
        assert_eq!(recent_projects(&db).unwrap(), updated);
        assert!(is_build_output(&updated[0]));
        assert!(!is_build_output(env!("CARGO_MANIFEST_DIR")));
        let forgotten = forget_projects(&db, Some(&updated[1])).unwrap();
        assert_eq!(forgotten.len(), 9);
        assert!(!forgotten.contains(&updated[1]));
        assert_eq!(recent_projects(&db).unwrap(), forgotten);
        assert!(forget_projects(&db, None).unwrap().is_empty());
        assert!(recent_projects(&db).unwrap().is_empty());
        std::fs::remove_dir_all(directory).unwrap();
    }
    fn fixture() -> Catalogue {
        let mut catalogue: Catalogue = serde_json::from_str(include_str!(
            "../tests/fixtures/material-context/birch1137.json"
        ))
        .unwrap();
        catalogue.provenance.material_count = catalogue.materials.len();
        catalogue.provenance.recipe_count = catalogue
            .materials
            .iter()
            .map(|m| m.raw_detail["machineParas"].as_array().unwrap().len())
            .sum();
        catalogue
    }
    #[test]
    fn recent_cache_is_bounded_persistent_and_preserves_legacy_and_preferences() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/storage-tests")
            .join(format!(
                "recent-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        let path = directory.join("library.sqlite3");
        let original = fixture();
        save_catalogue(&path, &original).unwrap();
        save_setting(&path, b"preserved").unwrap();
        for id in 0..55 {
            let mut single = fixture();
            single.materials[0].id = id;
            single.materials[0].raw_list["id"] = serde_json::json!(id);
            single.materials[0].raw_detail["id"] = serde_json::json!(id);
            remember_materials(&path, single).unwrap();
        }
        let recent = load_recent_catalogue(&path).unwrap();
        assert_eq!(recent.materials.len(), 50);
        assert!(recent.material(4).is_none());
        assert!(recent.material(5).is_some());
        assert!(!recent.provenance.complete_for_query);
        assert_eq!(setting(&path).unwrap().unwrap(), b"preserved");
        assert_eq!(
            load_catalogue(&path)
                .unwrap()
                .unwrap()
                .snapshot_sha256()
                .unwrap(),
            original.snapshot_sha256().unwrap()
        );
        let mut controller = crate::Controller::new();
        controller.use_application_storage(path.clone()).unwrap();
        assert_eq!(
            controller.material_catalogue().unwrap().0.materials.len(),
            50
        );
        let mut viewed_again = recent.clone();
        viewed_again.materials.retain(|m| m.id == 5);
        viewed_again.provenance.material_count = 1;
        viewed_again.provenance.recipe_count = viewed_again.variants(5).unwrap().len();
        remember_materials(&path, viewed_again).unwrap();
        assert_eq!(load_recent(&path).unwrap().order[0], 5);
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn fresh_install_offers_the_starter_set_and_keeps_it_after_a_view() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/storage-tests")
            .join(format!("starter-{:032x}", rand::random::<u128>()));
        let path = directory.join("library.sqlite3");
        let starter_ids = vec![1137, 900001, 900002, 900003];
        let mut controller = crate::Controller::new();
        controller.use_application_storage(path.clone()).unwrap();
        let ids = |c: &crate::Controller| -> Vec<i64> {
            let (catalogue, _) = c.material_catalogue().unwrap();
            catalogue.materials.iter().map(|m| m.id).collect()
        };
        assert_eq!(ids(&controller), starter_ids);
        assert_eq!(recent_material_order(&path).unwrap(), starter_ids);
        // Viewing one moves it first; the rest of the starter set stays in Recent.
        let mut acrylic = crate::material_catalogue::starter_catalogue().unwrap();
        acrylic.materials.retain(|m| m.id == 900002);
        acrylic.provenance.material_count = 1;
        acrylic.provenance.recipe_count = acrylic.variants(900002).unwrap().len();
        controller.install_downloaded_catalogue(acrylic).unwrap();
        assert_eq!(ids(&controller), starter_ids);
        assert_eq!(
            recent_material_order(&path).unwrap(),
            vec![900002, 1137, 900001, 900003]
        );
        let mut restarted = crate::Controller::new();
        restarted.use_application_storage(path).unwrap();
        assert_eq!(ids(&restarted), starter_ids);
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn peer_and_activation_retain_the_application_font_registry() {
        let fonts = crate::text::FontRegistry::bundled();
        let active = crate::Controller::with_fonts(fonts.clone());
        assert!(std::sync::Arc::ptr_eq(
            &fonts,
            &active.application_peer().clipboard_fonts()
        ));
        let mut parked = crate::Controller::new();
        parked.sync_application_from(&active);
        assert!(std::sync::Arc::ptr_eq(&fonts, &parked.clipboard_fonts()));
    }
    #[test]
    fn explicit_import_preserves_legacy_cache_and_recent_startup_is_separate() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/storage-tests")
            .join(format!(
                "controller-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        let path = directory.join("library.sqlite3");
        let cache = directory.join("catalogues/xtool-m1-ultra-20261010.json");
        let original = fixture();
        crate::material_catalogue::CatalogueCache::new(cache.clone())
            .replace(&original)
            .unwrap();
        let mut controller = crate::Controller::new();
        controller.use_application_storage(path.clone()).unwrap();
        // A fresh install starts with the bundled starter set, not an empty library.
        assert_eq!(
            controller.material_catalogue().unwrap().1,
            crate::material_catalogue::starter_catalogue()
                .unwrap()
                .snapshot_sha256()
                .unwrap()
        );
        controller.load_material_catalogue(&cache).unwrap();
        assert_eq!(
            controller.material_catalogue().unwrap().0.materials.len(),
            original.materials.len()
        );
        controller.add_rectangle(10., 10., 20., 20.).unwrap();
        // Exercise the import boundary with a complete synthetic acquisition envelope.
        let source = directory.join("source");
        std::fs::create_dir_all(source.join("list")).unwrap();
        std::fs::create_dir_all(source.join("detail")).unwrap();
        let record = &original.materials[0];
        let encode = |value: serde_json::Value| serde_json::to_vec(&value).unwrap();
        let hash = |bytes: &[u8]| {
            use sha2::Digest;
            format!("{:x}", sha2::Sha256::digest(bytes))
        };
        let list = encode(
            serde_json::json!({"code":0,"data":{"pagination":{"current":1,"pageSize":100,"total":1},"materials":[record.raw_list]}}),
        );
        let detail = encode(serde_json::json!({"code":0,"data":record.raw_detail}));
        std::fs::write(source.join("list/0001.json"), &list).unwrap();
        std::fs::write(source.join(format!("detail/{}.json", record.id)), &detail).unwrap();
        let mut manifest = serde_json::to_value(&original.provenance).unwrap();
        manifest["list_total"] = serde_json::json!(1);
        manifest["official_ids"] = serde_json::json!([record.id]);
        manifest["request"]["pageSize"] = serde_json::json!(100);
        manifest["pages"] = serde_json::json!([{"page":1,"count":1,"sha256":hash(&list)}]);
        manifest["details"] = serde_json::json!({(record.id.to_string()):{"sha256":hash(&detail),"channel":"xtool","machine_paras":record.raw_detail["machineParas"].as_array().unwrap().len()}});
        manifest["failures"] = serde_json::json!({});
        std::fs::write(source.join("manifest.json"), encode(manifest)).unwrap();
        let legacy_bytes = std::fs::read(&cache).unwrap();
        inject_next_temp_trigger(
            "CREATE TEMP TRIGGER reject_material BEFORE INSERT ON main.materials BEGIN SELECT RAISE(ABORT, 'test import failure'); END;",
        );
        assert!(
            controller
                .import_material_catalogue(&source, &cache)
                .unwrap_err()
                .to_string()
                .contains("test import failure")
        );
        assert_eq!(std::fs::read(&cache).unwrap(), legacy_bytes);
        assert_eq!(
            controller.material_catalogue().unwrap().1,
            original.snapshot_sha256().unwrap()
        );
        assert_eq!(
            load_catalogue(&path)
                .unwrap()
                .unwrap()
                .snapshot_sha256()
                .unwrap(),
            original.snapshot_sha256().unwrap()
        );
        controller
            .import_material_catalogue(&source, &cache)
            .unwrap();
        assert_eq!(std::fs::read(&cache).unwrap(), legacy_bytes);
        let standalone_cache = directory.join("standalone.json");
        crate::Controller::new()
            .import_material_catalogue(&source, &standalone_cache)
            .unwrap();
        assert_eq!(
            crate::material_catalogue::CatalogueCache::new(standalone_cache)
                .load()
                .unwrap()
                .snapshot_sha256()
                .unwrap(),
            controller.material_catalogue().unwrap().1
        );
        let mut replacement = fixture();
        replacement.provenance.finished_at_utc = "later synthetic fixture".into();
        crate::material_catalogue::CatalogueCache::new(cache.clone())
            .replace(&replacement)
            .unwrap();
        controller.load_material_catalogue(&cache).unwrap();
        std::fs::write(&cache, b"invalid cache").unwrap();
        assert!(controller.load_material_catalogue(&cache).is_err());
        assert_eq!(
            controller.material_catalogue().unwrap().1,
            replacement.snapshot_sha256().unwrap()
        );
        let mut restarted = crate::Controller::new();
        restarted.use_application_storage(path).unwrap();
        assert_eq!(
            restarted.material_catalogue().unwrap().1,
            crate::material_catalogue::starter_catalogue()
                .unwrap()
                .snapshot_sha256()
                .unwrap()
        );
        let peer = controller.application_peer();
        assert_eq!(
            peer.material_catalogue().unwrap().1,
            replacement.snapshot_sha256().unwrap()
        );
        assert_eq!(controller.document().shapes.len(), 1);
        assert!(peer.document().shapes.is_empty());
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn offline_restart_and_failed_import_preserve_settings_and_full_records() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/storage-tests")
            .join(format!(
                "{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        let path = directory.join("library.sqlite3");
        assert!(load_catalogue(&path).unwrap().is_none());
        let original = fixture();
        save_catalogue(&path, &original).unwrap();
        save_setting(&path, b"saved settings").unwrap();
        let restarted = load_catalogue(&path).unwrap().unwrap();
        assert_eq!(
            restarted.snapshot_sha256().unwrap(),
            original.snapshot_sha256().unwrap()
        );
        assert_eq!(
            restarted.materials[0].raw_detail,
            original.materials[0].raw_detail
        );
        let mut invalid = fixture();
        invalid.provenance.material_count += 1;
        assert!(save_catalogue(&path, &invalid).is_err());
        assert_eq!(
            load_catalogue(&path)
                .unwrap()
                .unwrap()
                .snapshot_sha256()
                .unwrap(),
            original.snapshot_sha256().unwrap()
        );
        assert_eq!(setting(&path).unwrap().unwrap(), b"saved settings");
        // A database failure after DELETE must roll the whole replacement back.
        inject_next_temp_trigger(
            "CREATE TEMP TRIGGER reject_material BEFORE INSERT ON main.materials BEGIN SELECT RAISE(ABORT, 'test import failure'); END;",
        );
        assert!(
            save_catalogue(&path, &original)
                .unwrap_err()
                .to_string()
                .contains("test import failure")
        );
        assert_eq!(
            load_catalogue(&path)
                .unwrap()
                .unwrap()
                .snapshot_sha256()
                .unwrap(),
            original.snapshot_sha256().unwrap()
        );
        open(&path)
            .unwrap()
            .pragma_update(None, "user_version", 2)
            .unwrap();
        assert!(
            save_catalogue(&path, &original)
                .unwrap_err()
                .to_string()
                .contains("schema 2")
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(test)]
mod trusted_device_tests {
    use super::*;
    fn profile() -> TrustedDevice {
        TrustedDevice {
            address: "127.0.0.1:28900".parse().unwrap(),
            leaf_sha256: "ab".repeat(32),
            timezone: "UTC".into(),
            expected_identity: crate::identity::ExpectedIdentity {
                machine_type: "M1 Ultra".into(),
                laser_power: 20.0,
                firmware: Some("1.0".into()),
            },
        }
    }
    #[test]
    fn trusted_device_storage_roundtrip_and_pin_continuity() {
        let directory =
            PathBuf::from("target").join(format!("trusted-storage-{}", rand::random::<u64>()));
        let path = directory.join("library.sqlite3");
        save_trusted_device(&path, profile()).unwrap();
        let loaded = trusted_devices(&path).unwrap();
        assert_eq!(loaded.profiles.len(), 1);
        assert_eq!(loaded.profiles[0].leaf_sha256, "ab".repeat(32));
        assert_eq!(
            loaded.profiles[0].expected_identity.firmware.as_deref(),
            Some("1.0")
        );
        let mut changed = profile();
        changed.leaf_sha256 = "cd".repeat(32);
        assert!(save_trusted_device(&path, changed).is_err());
        assert_eq!(
            trusted_devices(&path).unwrap().profiles[0].leaf_sha256,
            "ab".repeat(32)
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn trusted_device_storage_serializes_conflicting_first_trust() {
        let directory =
            PathBuf::from("target").join(format!("trusted-concurrent-{}", rand::random::<u64>()));
        let path = directory.join("library.sqlite3");
        trusted_devices(&path).unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let workers: Vec<_> = ["ab", "cd"]
            .into_iter()
            .map(|pin| {
                let path = path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let mut device = profile();
                    device.leaf_sha256 = pin.repeat(32);
                    barrier.wait();
                    (pin, save_trusted_device(&path, device))
                })
            })
            .collect();
        let outcomes: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
        assert_eq!(
            outcomes.iter().filter(|(_, result)| result.is_ok()).count(),
            1
        );
        let winner = outcomes
            .iter()
            .find(|(_, result)| result.is_ok())
            .unwrap()
            .0;
        assert_eq!(
            trusted_devices(&path).unwrap().profiles[0].leaf_sha256,
            winner.repeat(32)
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn trusted_device_storage_rejects_invalid_duplicate_and_oversized_data() {
        let directory =
            PathBuf::from("target").join(format!("trusted-storage-{}", rand::random::<u64>()));
        let path = directory.join("library.sqlite3");
        let duplicate = TrustedDevices {
            profiles: vec![profile(), profile()],
        };
        let connection = open(&path).unwrap();
        for bytes in [
            serde_json::to_vec(&duplicate).unwrap(),
            vec![b' '; 32769],
            b"{} bad".to_vec(),
        ] {
            connection
                .execute(
                    "INSERT OR REPLACE INTO settings(key,value) VALUES('trusted_devices_v1',?1)",
                    [bytes],
                )
                .unwrap();
            assert!(trusted_devices(&path).is_err());
        }
        let mut invalid = profile();
        invalid.leaf_sha256 = "00".repeat(32);
        assert!(
            TrustedDevices {
                profiles: vec![invalid]
            }
            .validate()
            .is_err()
        );
        drop(connection);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
