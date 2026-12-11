//! Independent bounded reader shared by fixed Process-transfer oracles.
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::{Cursor, Read},
};
use zip::ZipArchive;
pub const MAX_ARCHIVE: usize = 1024 * 1024;
const MAX_MEMBER: usize = 65536;
const MEMBERS: [&str; 2] = ["1-laser_gcode.txt", "describe.json"];
pub fn descriptor() -> Value {
    json!({"task_total":1,"task_list":["t_0"],"t_0":{"cycle_num":1,"tool_type":"Laser","file_name":MEMBERS[0]}})
}
// zip 8 stores entries by name and silently collapses duplicates. Check physical
// central records using the crate's validated directory offset before extraction.
pub fn unique_central_members(bytes: &[u8], start: u64, allowed: &[&str; 2]) -> Result<(), String> {
    let mut at = usize::try_from(start).map_err(|_| "central directory offset overflow")?;
    let directory_start = at;
    let mut names = BTreeSet::new();
    while bytes.get(at..at.saturating_add(4)) == Some(b"PK\x01\x02") {
        let header = bytes
            .get(at..at.saturating_add(46))
            .ok_or("truncated central entry")?;
        if header[34..36] != [0, 0]
            || [20, 24, 42]
                .iter()
                .any(|offset| header[*offset..*offset + 4] == [255; 4])
        {
            return Err("unsupported multipart or ZIP64 task archive".into());
        }
        let length = |offset| usize::from(u16::from_le_bytes([header[offset], header[offset + 1]]));
        let name_len = length(28);
        let extra_len = length(30);
        let comment_len = length(32);
        let end = at
            .checked_add(46 + name_len + extra_len + comment_len)
            .ok_or("central entry length overflow")?;
        if end > bytes.len() {
            return Err("truncated central entry".into());
        }
        let name = &bytes[at + 46..at + 46 + name_len];
        if !allowed.iter().any(|member| member.as_bytes() == name) || !names.insert(name) {
            return Err("unexpected, missing or duplicated task member".into());
        }
        at = end;
    }
    if names.len() != 2 {
        return Err("unexpected, missing or duplicated task member".into());
    }
    // These tiny fixed fixtures use ordinary single-disk ZIP records. Do not
    // infer duplicate counts from a ZIP64/digital-signature extension.
    let end = bytes
        .get(at..at.saturating_add(22))
        .ok_or("missing ZIP end record")?;
    if &end[..4] != b"PK\x05\x06" || end[4..8] != [0; 4] {
        return Err("unsupported multipart or ZIP64 task archive".into());
    }
    let count = |offset| u16::from_le_bytes([end[offset], end[offset + 1]]);
    let declared_size = u32::from_le_bytes(end[12..16].try_into().unwrap()) as usize;
    if count(8) != 2 || count(10) != 2 || declared_size != at - directory_start {
        return Err("central directory count or size mismatch".into());
    }
    Ok(())
}
pub fn members(bytes: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    if bytes.len() > MAX_ARCHIVE {
        return Err("transfer archive exceeds fixture bound".into());
    }
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    if zip.len() != 2 {
        return Err("unexpected, missing or duplicated task member".into());
    }
    unique_central_members(bytes, zip.central_directory_start(), &MEMBERS)?;
    let mut contents = [Vec::new(), Vec::new()];
    let mut seen = BTreeSet::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let member = entry.name().map_err(|e| e.to_string())?.into_owned();
        let index = MEMBERS
            .iter()
            .position(|name| *name == member)
            .ok_or("unexpected task member")?;
        if !seen.insert(index)
            || entry.is_dir()
            || entry.encrypted()
            || entry.size() > MAX_MEMBER as u64
        {
            return Err("task member oversized, encrypted or unexpected".into());
        }
        let declared = entry.size();
        entry
            .by_ref()
            .take(MAX_MEMBER as u64 + 1)
            .read_to_end(&mut contents[index])
            .map_err(|e| e.to_string())?;
        if contents[index].len() > MAX_MEMBER {
            return Err("task member oversized".into());
        }
        if contents[index].len() as u64 != declared {
            return Err("task member size mismatch".into());
        }
    }
    let actual: Value = serde_json::from_slice(&contents[1]).map_err(|e| e.to_string())?;
    if actual != descriptor() {
        return Err("task descriptor changes file, tool or cycle count".into());
    }
    let [program, description] = contents;
    Ok((program, description))
}
