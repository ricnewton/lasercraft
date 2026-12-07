//! Durable uncertainty, independent of cached image bytes. No device authority.
use super::{Path, StorageError, open as open_database};
use crate::firmware_update::{DurablePhase, Receipt};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior};

const KEY: &str = "firmware_receipt";
const MAX_BYTES: usize = 4096;

fn open(path: &Path) -> Result<rusqlite::Connection, StorageError> {
    let connection = open_database(path)?;
    // Commit barriers must not inherit a weaker connection durability setting.
    connection.pragma_update(None, "synchronous", "FULL")?;
    let synchronous: u32 = connection.pragma_query_value(None, "synchronous", |r| r.get(0))?;
    if synchronous != 2 {
        return Err("Firmware receipt requires FULL synchronous storage".into());
    }
    Ok(connection)
}

fn read(tx: &Transaction<'_>) -> Result<Option<Receipt>, StorageError> {
    let value: Option<Option<Vec<u8>>> = tx.query_row(
        "SELECT CASE WHEN typeof(value)='blob' AND length(value)<=?2 THEN value END FROM settings WHERE key=?1",
        rusqlite::params![KEY, MAX_BYTES], |r| r.get(0),
    ).optional()?;
    value
        .map(|bytes| {
            let bytes = bytes.ok_or("Invalid firmware receipt size or type")?;
            let receipt: Receipt = serde_json::from_slice(&bytes)?;
            receipt.validate()?;
            Ok(receipt)
        })
        .transpose()
}
fn write(tx: &Transaction<'_>, receipt: &Receipt) -> Result<(), StorageError> {
    receipt.validate()?;
    let bytes = serde_json::to_vec(receipt)?;
    if bytes.len() > MAX_BYTES {
        return Err("Firmware receipt exceeds size limit".into());
    }
    tx.execute("INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        rusqlite::params![KEY, bytes])?;
    Ok(())
}

/// Errors must leave startup device work blocked; they never mean no receipt.
pub fn load(path: &Path) -> Result<Option<Receipt>, StorageError> {
    let mut connection = open(path)?;
    let tx = connection.transaction()?;
    read(&tx)
}

/// Reserve durably before any update write. An unresolved receipt cannot be replaced,
/// even by a second application process. A resolved receipt remains as last history.
pub fn reserve(path: &Path, receipt: &Receipt) -> Result<(), StorageError> {
    receipt.validate()?;
    if receipt.phase != DurablePhase::Prepared {
        return Err("Receipt must begin prepared".into());
    }
    let mut connection = open(path)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if read(&tx)?.is_some_and(|old| old.unresolved() || old.id == receipt.id) {
        return Err("A firmware receipt already reserves this operation".into());
    }
    write(&tx, receipt)?;
    Ok(tx.commit()?)
}

/// Commit this barrier before writing any commit bytes. Repeated calls are allowed
/// for the same receipt; this does not authorize sending a second commit.
pub fn commit_barrier(path: &Path, id: &str) -> Result<(), StorageError> {
    transition(path, id, DurablePhase::CommitMayHaveBeenSent)
}
/// Caller has confirmed no commit began; refuse clearing any uncertain commit.
pub fn resolve_without_commit(path: &Path, id: &str) -> Result<(), StorageError> {
    transition(path, id, DurablePhase::NotCommitted)
}
/// Call only after fresh target observation and explicit acceptance. Persist this
/// successfully before releasing the controller reservation or publishing success.
pub fn resolve_accepted(path: &Path, id: &str) -> Result<(), StorageError> {
    transition(path, id, DurablePhase::Accepted)
}
fn transition(path: &Path, id: &str, next: DurablePhase) -> Result<(), StorageError> {
    let mut connection = open(path)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut receipt = read(&tx)?.ok_or("Firmware receipt is missing")?;
    if receipt.id != id {
        return Err("Firmware receipt changed".into());
    }
    if receipt.phase != next
        && !matches!(
            (receipt.phase, next),
            (
                DurablePhase::Prepared,
                DurablePhase::CommitMayHaveBeenSent | DurablePhase::NotCommitted
            ) | (DurablePhase::CommitMayHaveBeenSent, DurablePhase::Accepted)
        )
    {
        return Err("Invalid firmware receipt transition".into());
    }
    receipt.phase = next;
    write(&tx, &receipt)?;
    Ok(tx.commit()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::firmware_update::{Binding, Phase, Snapshot};
    use crate::identity::ExpectedIdentity;
    use std::{path::PathBuf, sync::Arc};

    fn path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/firmware-receipt-tests")
            .join(crate::identity::uuid().unwrap())
            .join("library.sqlite3")
    }
    fn receipt() -> Receipt {
        Receipt::prepared(
            &Snapshot {
                binding: Binding {
                    attempt_id: 1,
                    profile_generation: 2,
                    owner_token: 3,
                    connection_epoch: 4,
                },
                phase: Phase::Preparing,
                release_version: "40.41.018".into(),
                target_version: "40.41.018.2020.01.ht4".into(),
                previous_version: crate::identity::SIMULATOR_FIRMWARE.into(),
                sha256: "a".repeat(64),
                size: 69_037_625,
                transferred: 0,
                error: None,
            },
            "127.0.0.1:28900".parse().unwrap(),
            crate::identity::simulator_leaf_pin(),
            ExpectedIdentity {
                machine_type: "M1 Ultra".into(),
                laser_power: 20.0,
                firmware: Some(crate::identity::SIMULATOR_FIRMWARE.into()),
            },
        )
        .unwrap()
    }

    #[test]
    fn receipt_survives_restart_without_image_and_uncertain_commit_cannot_be_cleared() {
        let path = path();
        assert!(load(&path).unwrap().is_none());
        let first = receipt();
        reserve(&path, &first).unwrap();
        assert_eq!(load(&path).unwrap(), Some(first.clone()));
        assert!(reserve(&path, &receipt()).is_err());
        assert!(resolve_accepted(&path, &first.id).is_err());
        commit_barrier(&path, &first.id).unwrap();
        commit_barrier(&path, &first.id).unwrap();
        assert_eq!(
            load(&path).unwrap().unwrap().phase,
            DurablePhase::CommitMayHaveBeenSent
        );
        assert!(resolve_without_commit(&path, &first.id).is_err());
        assert!(resolve_accepted(&path, "stale").is_err());
        resolve_accepted(&path, &first.id).unwrap();
        let next = receipt();
        reserve(&path, &next).unwrap();
        assert!(commit_barrier(&path, &first.id).is_err());
        assert!(resolve_accepted(&path, &first.id).is_err());
        resolve_without_commit(&path, &next.id).unwrap();
        assert!(!load(&path).unwrap().unwrap().unresolved());
        assert!(
            reserve(&path, &next).is_err(),
            "Never reuse a historical receipt ID"
        );
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn failed_barrier_and_acceptance_preserve_durable_phase() {
        let path = path();
        let record = receipt();
        reserve(&path, &record).unwrap();
        super::super::inject_next_temp_trigger(
            "CREATE TEMP TRIGGER reject_receipt BEFORE UPDATE ON main.settings WHEN OLD.key='firmware_receipt' BEGIN SELECT RAISE(ABORT,'injected write failure'); END;",
        );
        assert!(
            commit_barrier(&path, &record.id)
                .unwrap_err()
                .to_string()
                .contains("injected write failure")
        );
        assert_eq!(load(&path).unwrap().unwrap().phase, DurablePhase::Prepared);
        commit_barrier(&path, &record.id).unwrap();
        super::super::inject_next_temp_trigger(
            "CREATE TEMP TRIGGER reject_receipt BEFORE UPDATE ON main.settings WHEN OLD.key='firmware_receipt' BEGIN SELECT RAISE(ABORT,'injected write failure'); END;",
        );
        assert!(
            resolve_accepted(&path, &record.id)
                .unwrap_err()
                .to_string()
                .contains("injected write failure")
        );
        assert_eq!(
            load(&path).unwrap().unwrap().phase,
            DurablePhase::CommitMayHaveBeenSent
        );
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn competing_connections_cannot_replace_unresolved_receipt() {
        let path = path();
        // Initialize schema before racing independent connections (not shared locks).
        assert!(load(&path).unwrap().is_none());
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let workers: Vec<_> = (0..2)
            .map(|_| {
                let path = path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let record = receipt();
                    barrier.wait();
                    let result = reserve(&path, &record);
                    (record, result)
                })
            })
            .collect();
        let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
        assert_eq!(
            results.iter().filter(|(_, result)| result.is_ok()).count(),
            1
        );
        let winner = results
            .into_iter()
            .find(|(_, result)| result.is_ok())
            .unwrap()
            .0;
        assert_eq!(load(&path).unwrap(), Some(winner));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn corrupt_or_untrusted_receipt_never_looks_like_missing_state() {
        let path = path();
        let record = receipt();
        reserve(&path, &record).unwrap();
        let connection = open(&path).unwrap();
        for (key, value) in [
            ("format", serde_json::json!(2)),
            ("endpoint", serde_json::json!("192.168.1.2:28900")),
            ("leaf_sha256", serde_json::json!("a".repeat(64))),
            ("content_id", serde_json::json!("other")),
            ("id", serde_json::json!("invalid")),
            ("target_version", serde_json::json!("x".repeat(129))),
            ("image_sha256", serde_json::json!("not a digest")),
        ] {
            let mut value_record = serde_json::to_value(&record).unwrap();
            value_record[key] = value;
            connection
                .execute(
                    "UPDATE settings SET value=?1 WHERE key='firmware_receipt'",
                    [serde_json::to_vec(&value_record).unwrap()],
                )
                .unwrap();
            assert!(load(&path).is_err());
            assert!(reserve(&path, &receipt()).is_err());
        }
        for field in ["attempt_id", "owner_token", "connection_epoch"] {
            let mut value = serde_json::to_value(&record).unwrap();
            value["original_binding"][field] = serde_json::json!(0);
            connection
                .execute(
                    "UPDATE settings SET value=?1 WHERE key='firmware_receipt'",
                    [serde_json::to_vec(&value).unwrap()],
                )
                .unwrap();
            assert!(load(&path).is_err());
        }
        let mut zero_generation = record.clone();
        zero_generation.original_binding.profile_generation = 0;
        assert!(zero_generation.validate().is_ok());
        for sql in [
            "UPDATE settings SET value=zeroblob(4097)",
            "UPDATE settings SET value='not a blob'",
            "UPDATE settings SET value=x'00'",
        ] {
            connection.execute_batch(sql).unwrap();
            assert!(load(&path).is_err());
        }
        drop(connection);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
