//! Exact observed Studio square bytes with only the declared X-offset29-to0 map.
use super::transfer_archive;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Write};
use zip::{ZipWriter, write::SimpleFileOptions};
pub const MAX_ARCHIVE: usize = transfer_archive::MAX_ARCHIVE;
pub const REFERENCE_SHA: &str = "09c543f11e8594fdd0701fc664c9d9f75db27a47ae2afb71565f27767c0c243a";
pub const REFERENCE: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../tests/fixtures/evidence/workflow-reset/process-estimator-differential/baseline.gcode"
));
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn expected_program(reference: &[u8]) -> Result<Vec<u8>, String> {
    if sha(reference) != REFERENCE_SHA {
        return Err("retained Studio reference hash changed".into());
    }
    let mut expected = std::str::from_utf8(reference)
        .map_err(|e| e.to_string())?
        .to_owned();
    for (before, after, count) in [
        ("\"x\":29", "\"x\":0", 1),
        ("X116", "X145", 4),
        ("X126", "X155", 2),
    ] {
        if expected.matches(before).count() != count {
            return Err("reference mapping occurrence count changed".into());
        }
        expected = expected.replace(before, after);
    }
    Ok(expected.into_bytes())
}
pub fn verify(archive: &[u8]) -> Result<Value, String> {
    let (program, _) = transfer_archive::members(archive)?;
    if program != expected_program(REFERENCE)? {
        return Err("received program differs from mapped Studio reference".into());
    }
    Ok(
        json!({"archive_bytes":archive.len(),"archive_sha256":sha(archive),"program_bytes":program.len(),"program_sha256":sha(&program),"native_reference_sha256":REFERENCE_SHA,"qualification":"exact observed native program with explicit X-offset29-to0 mapping only"}),
    )
}
fn package(program: &[u8], description: &Value, extra: bool) -> Result<Vec<u8>, String> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in [
        ("1-laser_gcode.txt", program.to_vec()),
        (
            "describe.json",
            serde_json::to_vec(description).map_err(|e| e.to_string())?,
        ),
    ] {
        zip.start_file(name, options).map_err(|e| e.to_string())?;
        zip.write_all(&bytes).map_err(|e| e.to_string())?;
    }
    if extra {
        zip.start_file("unreviewed.txt", options)
            .map_err(|e| e.to_string())?;
        zip.write_all(b"extra").map_err(|e| e.to_string())?;
    }
    Ok(zip.finish().map_err(|e| e.to_string())?.into_inner())
}
pub fn self_test() -> Result<(), String> {
    let good = expected_program(REFERENCE)?;
    let description = transfer_archive::descriptor();
    verify(&package(&good, &description, false)?)?;
    let text = std::str::from_utf8(&good).map_err(|e| e.to_string())?;
    let mut wrong_descriptor = description.clone();
    wrong_descriptor["task_total"] = json!(2);
    let cases = [
        package(
            text.replace("S10F960", "S90F960").as_bytes(),
            &description,
            false,
        )?,
        package(
            text.replace("X155Y155", "X156Y155").as_bytes(),
            &description,
            false,
        )?,
        package(
            text.replacen("G0X145Y145", "G1X145Y145", 1).as_bytes(),
            &description,
            false,
        )?,
        package(&good, &wrong_descriptor, false)?,
        package(&good, &description, true)?,
    ];
    for case in cases {
        if verify(&case).is_ok() {
            return Err("negative transfer mutation accepted".into());
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_corruption_is_refused() {
        let mut changed = REFERENCE.to_vec();
        changed[0] ^= 1;
        assert_eq!(
            expected_program(&changed).unwrap_err(),
            "retained Studio reference hash changed"
        );
    }
}
