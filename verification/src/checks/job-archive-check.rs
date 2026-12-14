//! Independent JOB-007 archive reader. This binary does not call Lasercraft's
//! job builder or decoder. ZIP and JSON are parsed with general-purpose crates.
use clap::Parser;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use zip::{CompressionMethod, ZipArchive};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const MAX_TASK_BYTES: usize = 16 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: usize = 17 * 1024 * 1024;
const TASK_NAME: &str = "1-laser_gcode.txt";
const DESCRIPTION_NAME: &str = "describe.json";
const DESCRIPTION: &[u8] = b"{\"task_total\":1,\"task_list\":[\"t_0\"],\"t_0\":{\"cycle_num\":1,\"tool_type\":\"Laser\",\"file_name\":\"1-laser_gcode.txt\"}}";

#[derive(Parser)]
#[command(about = "Independently check one local JOB-007 single-laser ZIP archive")]
struct Args {
    /// Archive to inspect. No builder or device process is launched.
    #[arg(long)]
    archive: PathBuf,
    /// Optional exact prepared task bytes to compare with the first entry.
    #[arg(long)]
    task: Option<PathBuf>,
    /// Optional independently produced second archive for byte determinism.
    #[arg(long)]
    repeat_archive: Option<PathBuf>,
}

fn fail(message: impl Into<String>) -> Box<dyn std::error::Error> {
    std::io::Error::other(message.into()).into()
}

fn bounded_file(path: &Path, maximum: usize) -> Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    if file.metadata()?.len() > maximum as u64 {
        return Err(fail(format!("{} exceeds {maximum} bytes", path.display())));
    }
    let mut bytes = Vec::new();
    file.take((maximum + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > maximum {
        return Err(fail(format!("{} exceeds {maximum} bytes", path.display())));
    }
    Ok(bytes)
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn inspect(archive_bytes: &[u8], task: Option<&[u8]>, repeated: Option<&[u8]>) -> Result<Value> {
    if archive_bytes.is_empty() || archive_bytes.len() > MAX_ARCHIVE_BYTES {
        return Err(fail("archive is empty or exceeds 17 MiB"));
    }
    if let Some(task) = task
        && (task.is_empty() || task.len() > MAX_TASK_BYTES)
    {
        return Err(fail("expected task is empty or exceeds 256 MiB"));
    }
    if let Some(repeated) = repeated
        && repeated != archive_bytes
    {
        return Err(fail("independent archive builds differ"));
    }

    let mut archive = ZipArchive::new(Cursor::new(archive_bytes))?;
    if archive.len() != 2 || !archive.comment().is_empty() {
        return Err(fail("archive must have two entries and no archive comment"));
    }
    let mut entries = Vec::with_capacity(2);
    for (index, expected_name) in [TASK_NAME, DESCRIPTION_NAME].into_iter().enumerate() {
        let entry = archive.by_index(index)?;
        if entry.name()? != expected_name || entry.is_dir() || entry.encrypted() {
            return Err(fail(format!("unexpected entry at position {index}")));
        }
        if entry.compression() != CompressionMethod::Deflated {
            return Err(fail(format!("{expected_name} is not deflated")));
        }
        if entry.extra_data().is_some_and(|bytes| !bytes.is_empty()) || !entry.comment().is_empty()
        {
            return Err(fail(format!("{expected_name} has extra data or a comment")));
        }
        let date = entry
            .last_modified()
            .ok_or_else(|| fail("entry timestamp missing"))?;
        let timestamp = [
            date.year(),
            date.month() as u16,
            date.day() as u16,
            date.hour() as u16,
            date.minute() as u16,
            date.second() as u16,
        ];
        if timestamp != [1980, 1, 1, 0, 0, 0] {
            return Err(fail(format!(
                "{expected_name} timestamp differs from local policy"
            )));
        }
        if entry.unix_mode().is_none_or(|mode| mode & 0o777 != 0o644) {
            return Err(fail(format!(
                "{expected_name} permissions differ from 0644"
            )));
        }
        let maximum = if index == 0 {
            MAX_TASK_BYTES
        } else {
            DESCRIPTION.len()
        };
        let declared_size = entry.size();
        if declared_size == 0 || declared_size > maximum as u64 {
            return Err(fail(format!("{expected_name} size exceeds local policy")));
        }
        let compressed_bytes = entry.compressed_size();
        let declared_crc = entry.crc32();
        let mut actual = Vec::new();
        entry.take((maximum + 1) as u64).read_to_end(&mut actual)?;
        if actual.len() > maximum
            || actual.len() as u64 != declared_size
            || crc32fast::hash(&actual) != declared_crc
        {
            return Err(fail(format!(
                "{expected_name} payload length or CRC mismatch"
            )));
        }
        if index == 0 {
            if task.is_some_and(|expected| expected != actual) {
                return Err(fail("task bytes differ from expected task"));
            }
        } else {
            if actual != DESCRIPTION {
                return Err(fail("description bytes differ from pinned JOB-007 schema"));
            }
            let description: Value = serde_json::from_slice(&actual)?;
            if description["t_0"]["cycle_num"] != 1 {
                return Err(fail("description task cycle differs"));
            }
        }
        entries.push(
            json!({"name":expected_name,"bytes":actual.len(),"crc32":format!("{declared_crc:08x}"),
            "sha256":sha256(&actual),"compressed_bytes":compressed_bytes,
            "timestamp":timestamp,"permissions":"0644"}),
        );
    }
    Ok(
        json!({"result":"PASS","reader":"Rust ZIP/JSON independent archive checker",
        "archive_bytes":archive_bytes.len(),"archive_sha256":sha256(archive_bytes),
        "deterministic_rebuild":repeated.map(|_| true),"entries":entries,
        "machine_sequence_verified":false,"device_acceptance_verified":false}),
    )
}

fn main() {
    if let Err(error) = run() {
        eprintln!("archive check failed: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args = Args::parse();
    let archive = bounded_file(&args.archive, MAX_ARCHIVE_BYTES)?;
    let task = args
        .task
        .as_deref()
        .map(|path| bounded_file(path, MAX_TASK_BYTES))
        .transpose()?;
    let repeat = args
        .repeat_archive
        .as_deref()
        .map(|path| bounded_file(path, MAX_ARCHIVE_BYTES))
        .transpose()?;
    let report = inspect(&archive, task.as_deref(), repeat.as_deref())?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const PINNED: &[u8] = include_bytes!(
        "../../../tests/fixtures/evidence/native-canonical-adapter-20261016/received-task.zip"
    );
    const PINNED_HASH: &str = "74a9bdfa72bdd7de4e02ba4858be67be79aa2a3e80aac82afcfc20563f02c441";

    #[test]
    fn retained_native_archive_has_exact_job_contract() {
        let report = inspect(PINNED, None, Some(PINNED)).unwrap();
        assert_eq!(report["archive_sha256"], PINNED_HASH);
        assert_eq!(
            report["entries"][0]["sha256"],
            "f1ffa4c4193eae2e297ebfca26168a477715a4a8c15c07efec0ec8f72252990f"
        );
        assert_eq!(report["entries"][1]["bytes"], 110);
        assert_eq!(report["deterministic_rebuild"], true);
        assert_eq!(report["device_acceptance_verified"], false);
    }

    #[test]
    fn unknown_determinism_is_not_reported_as_pass() {
        assert!(inspect(PINNED, None, None).unwrap()["deterministic_rebuild"].is_null());
        assert!(inspect(PINNED, None, Some(b"different")).is_err());
    }

    #[test]
    fn rejects_wrong_task_and_corrupt_archive() {
        assert!(inspect(PINNED, Some(b"wrong task"), None).is_err());
        let mut corrupted = PINNED.to_vec();
        corrupted[100] ^= 0x80;
        assert!(inspect(&corrupted, None, None).is_err());
    }

    #[test]
    fn rejects_wrong_entry_name_and_truncation() {
        let mut renamed = PINNED.to_vec();
        let needle = TASK_NAME.as_bytes();
        let position = renamed
            .windows(needle.len())
            .rposition(|window| window == needle)
            .unwrap();
        renamed[position] = b'2';
        assert!(inspect(&renamed, None, None).is_err());
        assert!(inspect(&PINNED[..PINNED.len() - 20], None, None).is_err());
    }

    #[test]
    fn rejects_forged_declared_uncompressed_size() {
        let mut forged = PINNED.to_vec();
        let central = forged
            .windows(4)
            .position(|bytes| bytes == b"PK\x01\x02")
            .unwrap();
        let size_at = central + 24;
        let original = u32::from_le_bytes(forged[size_at..size_at + 4].try_into().unwrap());
        forged[size_at..size_at + 4].copy_from_slice(&(original - 1).to_le_bytes());
        assert!(inspect(&forged, None, None).is_err());
    }
}
