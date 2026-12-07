//! A single previously downloaded image, never a latest-version or device authority.
use super::*;
use crate::firmware::{MAIN_CONTENT_ID, MAX_IMAGE_BYTES, Package, VerifiedImage};
use serde::{Deserialize, Serialize};

const METADATA_LIMIT: usize = 64 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    format: u32,
    content_id: String,
    acquired_unix_seconds: u64,
    package: Package,
    sha256: String,
}

pub struct CachedFirmware {
    pub image: VerifiedImage,
    pub acquired_unix_seconds: u64,
}

/// Replace both values in one transaction. A failed write preserves the old image.
/// This stores integrity evidence, not vendor authentication or update permission.
pub fn save_firmware(path: &Path, image: &VerifiedImage) -> Result<(), StorageError> {
    crate::firmware::validate_package(image.package())?;
    let acquired_unix_seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| StorageError::Invalid(e.to_string()))?
        .as_secs();
    let metadata = serde_json::to_vec(&Metadata {
        format: 1,
        content_id: MAIN_CONTENT_ID.into(),
        acquired_unix_seconds,
        package: image.package().clone(),
        sha256: image.sha256().into(),
    })?;
    if metadata.len() > METADATA_LIMIT {
        return Err("Firmware cache metadata exceeds size limit".into());
    }
    let mut connection = open(path)?;
    let tx = connection.transaction()?;
    for (key, bytes) in [
        ("firmware_metadata", metadata.as_slice()),
        ("firmware_image", image.bytes()),
    ] {
        tx.execute(
            "INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, bytes],
        )?;
    }
    Ok(tx.commit()?)
}

/// Rehash bytes through the ordinary image verification boundary off the UI thread.
/// The callback may cancel. A successful read restores availability only.
pub fn load_firmware(
    path: &Path,
    progress: impl FnMut(u64, u64) -> bool,
) -> Result<Option<CachedFirmware>, StorageError> {
    let mut connection = open(path)?;
    let tx = connection.transaction()?;
    let bounded = |key: &str, limit: u64| -> Result<Option<Vec<u8>>, StorageError> {
        let row: Option<Option<Vec<u8>>> = tx
            .query_row(
                "SELECT CASE WHEN typeof(value)='blob' AND length(value)<=?2 THEN value END FROM settings WHERE key=?1",
                params![key, limit],
                |r| r.get(0),
            )
            .optional()?;
        row.map(|value| value.ok_or_else(|| "Invalid firmware cache size or type".into()))
            .transpose()
    };
    let metadata = bounded("firmware_metadata", METADATA_LIMIT as u64)?;
    // Check metadata before allocating the much larger image value.
    let Some(metadata) = metadata else {
        let image_exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM settings WHERE key='firmware_image')",
            [],
            |r| r.get(0),
        )?;
        return if image_exists {
            Err("Firmware cache metadata is missing".into())
        } else {
            Ok(None)
        };
    };
    let metadata: Metadata = serde_json::from_slice(&metadata)?;
    crate::firmware::validate_package(&metadata.package)?;
    if metadata.format != 1
        || metadata.content_id != MAIN_CONTENT_ID
        || metadata.acquired_unix_seconds == 0
        || metadata.sha256.len() != 64
        || !metadata
            .sha256
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err("Invalid firmware cache metadata".into());
    }
    let bytes = bounded("firmware_image", metadata.package.size.min(MAX_IMAGE_BYTES))?
        .ok_or("Firmware cache image is missing")?;
    // End the read transaction before hashing; writers need not wait on CPU work.
    tx.commit()?;
    let image = crate::firmware::verify_reader(&metadata.package, bytes.as_slice(), progress)?;
    if image.sha256() != metadata.sha256 {
        return Err("Firmware cache SHA-256 mismatch".into());
    }
    Ok(Some(CachedFirmware {
        image,
        acquired_unix_seconds: metadata.acquired_unix_seconds,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;

    fn image(bytes: &[u8]) -> VerifiedImage {
        let mut package = crate::firmware::parse_latest(include_bytes!(
            "../../tests/fixtures/evidence/firmware-research-20261021/latest-response.json"
        ))
        .unwrap()
        .unwrap();
        package.size = bytes.len() as u64;
        package.md5 = format!("{:x}", md5::Md5::digest(bytes));
        crate::firmware::verify_reader(&package, bytes, |_, _| true).unwrap()
    }
    fn database() -> PathBuf {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/firmware-cache-tests")
            .join(format!(
                "{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        std::fs::create_dir_all(&directory).unwrap();
        directory.join("library.sqlite3")
    }
    fn alter_metadata(path: &Path, change: impl FnOnce(&mut serde_json::Value)) {
        let connection = open(path).unwrap();
        let bytes: Vec<u8> = connection
            .query_row(
                "SELECT value FROM settings WHERE key='firmware_metadata'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let mut metadata = serde_json::from_slice(&bytes).unwrap();
        change(&mut metadata);
        connection
            .execute(
                "UPDATE settings SET value=?1 WHERE key='firmware_metadata'",
                [serde_json::to_vec(&metadata).unwrap()],
            )
            .unwrap();
    }

    #[test]
    fn restart_verifies_image_and_failed_replacement_preserves_previous_pair() {
        let path = database();
        assert!(load_firmware(&path, |_, _| true).unwrap().is_none());
        save_setting(&path, b"preferences remain").unwrap();
        let first = image(b"first verified download");
        save_firmware(&path, &first).unwrap();
        let restored = load_firmware(&path, |_, _| true).unwrap().unwrap();
        assert_eq!(restored.image.bytes(), first.bytes());
        assert_eq!(restored.image.package(), first.package());
        assert_eq!(restored.image.sha256(), first.sha256());
        assert!(restored.acquired_unix_seconds > 0);
        inject_next_temp_trigger(
            "CREATE TEMP TRIGGER refuse_image BEFORE UPDATE ON main.settings WHEN OLD.key='firmware_image' BEGIN SELECT RAISE(ABORT,'injected disk failure'); END;",
        );
        assert!(
            save_firmware(&path, &image(b"second different image"))
                .unwrap_err()
                .to_string()
                .contains("injected disk failure")
        );
        assert_eq!(
            load_firmware(&path, |_, _| true)
                .unwrap()
                .unwrap()
                .image
                .sha256(),
            first.sha256()
        );
        assert_eq!(setting(&path).unwrap().unwrap(), b"preferences remain");
        assert!(
            load_firmware(&path, |_, _| false)
                .err()
                .unwrap()
                .to_string()
                .contains("cancelled")
        );
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn corrupt_incomplete_and_oversized_cache_never_returns_verified_image() {
        let path = database();
        let valid = image(b"verified bytes");
        for change in [
            ("format", serde_json::json!(2)),
            ("content_id", serde_json::json!("other-device")),
            ("sha256", serde_json::json!("0".repeat(64))),
            ("acquired_unix_seconds", serde_json::json!(0)),
        ] {
            save_firmware(&path, &valid).unwrap();
            alter_metadata(&path, |m| m[change.0] = change.1);
            assert!(load_firmware(&path, |_, _| true).is_err());
        }
        for (field, value) in [
            ("release_version", serde_json::json!("bad\nversion")),
            ("name", serde_json::json!("x".repeat(257))),
            ("application_version", serde_json::json!("")),
            ("release_notes", serde_json::json!("x".repeat(32_769))),
        ] {
            save_firmware(&path, &valid).unwrap();
            alter_metadata(&path, |m| m["package"][field] = value);
            assert!(load_firmware(&path, |_, _| true).is_err());
        }
        for statement in [
            "UPDATE settings SET value=x'00' WHERE key='firmware_image'",
            "UPDATE settings SET value=zeroblob(100) WHERE key='firmware_image'",
            "UPDATE settings SET value=zeroblob(65537) WHERE key='firmware_metadata'",
            "UPDATE settings SET value='text is not a blob' WHERE key='firmware_metadata'",
            "DELETE FROM settings WHERE key='firmware_image'",
            "DELETE FROM settings WHERE key='firmware_metadata'",
        ] {
            save_firmware(&path, &valid).unwrap();
            open(&path).unwrap().execute_batch(statement).unwrap();
            assert!(load_firmware(&path, |_, _| true).is_err());
        }
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
