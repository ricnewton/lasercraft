//! Bounded local font discovery: fontconfig on Linux, the system and user font
//! folders on macOS and Windows. No shell, download or substitution.
use crate::text::{Face, FontFaceInput, FontRegistry, MAX_FACE_BYTES, MAX_FACES, MAX_FONT_BYTES};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashSet},
    io::Read,
};
#[cfg(target_os = "linux")]
use std::{
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
const MAX_OUTPUT: usize = 1024 * 1024;
#[cfg(target_os = "linux")]
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryDiagnostics {
    pub discovery_available: bool,
    pub inventory_complete: bool,
    pub listed_records: usize,
    pub loaded_faces: usize,
    pub skipped_faces: usize,
    pub notices: Vec<String>,
}
impl InventoryDiagnostics {
    fn notice(&mut self, s: &str) {
        self.inventory_complete = false;
        if self.notices.len() < 32 && !self.notices.iter().any(|notice| notice == s) {
            self.notices.push(s.chars().take(256).collect())
        }
    }
}
/// The bundled face plus every usable local face, each read and hashed once.
pub fn discover(bundled: Vec<FontFaceInput>) -> (FontRegistry, InventoryDiagnostics) {
    let (faces, diagnostics) = discover_faces(bundled);
    (FontRegistry::from_validated(faces), diagnostics)
}
fn discover_faces(bundled: Vec<FontFaceInput>) -> (Vec<Face>, InventoryDiagnostics) {
    let faces: Vec<Face> = bundled
        .into_iter()
        .map(|face| Face::new(face).expect("bundled faces are tested"))
        .collect();
    let mut diagnostics = InventoryDiagnostics {
        loaded_faces: faces.len(),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    let output = fontconfig_output();
    #[cfg(not(target_os = "linux"))]
    let output = font_folder_output();
    match output {
        Ok(output) => inventory_from_output(faces, diagnostics, &output),
        Err(message) => {
            diagnostics.notice(message);
            (faces, diagnostics)
        }
    }
}
fn inventory_from_output(
    mut faces: Vec<Face>,
    mut diagnostics: InventoryDiagnostics,
    output: &[u8],
) -> (Vec<Face>, InventoryDiagnostics) {
    if output.len() > MAX_OUTPUT {
        diagnostics.notice("Local font inventory output limit reached");
        return (faces, diagnostics);
    }
    diagnostics.discovery_available = true;
    diagnostics.inventory_complete = true;
    let text = match std::str::from_utf8(output) {
        Ok(t) => t,
        Err(_) => {
            diagnostics.notice("Local font inventory returned invalid UTF-8");
            return (faces, diagnostics);
        }
    };
    let mut records = BTreeSet::new();
    for line in text.lines() {
        diagnostics.listed_records += 1;
        if diagnostics.listed_records > MAX_FACES {
            diagnostics.notice("Local inventory record limit reached; list is partial");
            break;
        }
        if let Some((file, index)) = line.rsplit_once('\t') {
            if file.len() > 4096 || file.is_empty() {
                diagnostics.skipped_faces += 1;
                diagnostics.notice("Oversized or empty font inventory path skipped");
                continue;
            }
            match index.parse::<u32>() {
                Ok(index) if index <= 65535 => {
                    records.insert((file.to_string(), index));
                }
                _ => {
                    diagnostics.skipped_faces += 1;
                    diagnostics.notice("Unsupported font instance index skipped");
                }
            }
        } else {
            diagnostics.skipped_faces += 1;
            diagnostics.notice("Malformed local font inventory record skipped");
        }
    }
    let mut resident = faces.iter().map(|f| f.bytes.len()).sum();
    let mut identities: HashSet<_> = faces.iter().map(|f| f.font.clone()).collect();
    for (file, index) in records {
        if faces.len() >= MAX_FACES {
            diagnostics.notice("Font face limit reached; list is partial");
            break;
        }
        let bytes = match read_face(&file, resident) {
            Ok(b) => b,
            Err(message) => {
                diagnostics.skipped_faces += 1;
                diagnostics.notice(message);
                continue;
            }
        };
        let font = match read_fonts::FontRef::from_index(&bytes, index) {
            Ok(f) => f,
            Err(_) => {
                diagnostics.skipped_faces += 1;
                diagnostics.notice("Invalid local font face skipped");
                continue;
            }
        };
        let has = |tag: [u8; 4]| font.table_data(read_fonts::types::Tag::new(&tag)).is_some();
        if has(*b"fvar")
            || has(*b"COLR")
            || has(*b"CBDT")
            || has(*b"sbix")
            || (!has(*b"glyf") && !has(*b"CFF "))
        {
            diagnostics.skipped_faces += 1;
            diagnostics.notice("Variable, color, bitmap or unsupported outline face skipped");
            continue;
        }
        let face = match Face::new(FontFaceInput {
            bytes,
            face_index: index,
        }) {
            Ok(face) => face,
            Err(_) => {
                diagnostics.skipped_faces += 1;
                diagnostics.notice("Unsupported local face metadata skipped");
                continue;
            }
        };
        if !identities.insert(face.font.clone()) {
            continue;
        }
        resident += face.bytes.len();
        faces.push(face);
    }
    diagnostics.loaded_faces = faces.len();
    (faces, diagnostics)
}

fn read_face(file: &str, resident: usize) -> Result<Vec<u8>, &'static str> {
    let metadata = std::fs::metadata(file).map_err(|_| "Local font metadata unavailable")?;
    if !metadata.is_file() {
        return Err("Non-regular local font path skipped");
    }
    // Linux O_NONBLOCK prevents a swapped FIFO from hanging between metadata and open.
    #[cfg(target_os = "linux")]
    let mut f = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(0x800)
            .open(file)
    }
    .map_err(|_| "Local font face could not be opened")?;
    #[cfg(not(target_os = "linux"))]
    let mut f = std::fs::File::open(file).map_err(|_| "Local font face could not be opened")?;
    if !f
        .metadata()
        .map_err(|_| "Local font metadata unavailable")?
        .is_file()
    {
        return Err("Non-regular local font path skipped");
    }

    let size = f
        .metadata()
        .map_err(|_| "Local font metadata unavailable")?
        .len();
    if size > MAX_FACE_BYTES as u64 || size > MAX_FONT_BYTES.saturating_sub(resident) as u64 {
        return Err("Local font face/resident byte limit reached; face skipped");
    };
    let mut bytes = Vec::new();
    f.by_ref()
        .take((MAX_FACE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "Local font read failed")?;
    if bytes.len() > MAX_FACE_BYTES || bytes.len() > MAX_FONT_BYTES.saturating_sub(resident) {
        return Err("Local font grew beyond byte budget; face skipped");
    }
    Ok(bytes)
}
#[cfg(target_os = "linux")]
fn fontconfig_output() -> Result<Vec<u8>, &'static str> {
    let mut child = Command::new("/usr/bin/fc-list")
        .arg("--format=%{file}\t%{index}\n")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Local fontconfig discovery unavailable; bundled Lato remains available")?;
    let stdout = child
        .stdout
        .take()
        .ok_or("Local fontconfig output unavailable")?;
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout
            .take((MAX_OUTPUT + 1) as u64)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let start = Instant::now();
    let result = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                break if status.success() {
                    Ok(())
                } else {
                    Err("Local fontconfig discovery failed")
                };
            }
            Ok(None) if start.elapsed() < COMMAND_TIMEOUT => {
                thread::sleep(Duration::from_millis(5))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break Err("Local fontconfig discovery timed out");
            }
        }
    };
    let bytes = reader
        .join()
        .map_err(|_| "Font inventory reader failed")?
        .map_err(|_| "Font inventory output read failed")?;
    result?;
    if bytes.len() > MAX_OUTPUT {
        return Err("Local font inventory output limit reached; bundled Lato remains available");
    };
    Ok(bytes)
}
/// The font files under the system and user font folders, as fontconfig
/// would list them: one `path<TAB>face index` line per face.
#[cfg(not(target_os = "linux"))]
fn font_folder_output() -> Result<Vec<u8>, &'static str> {
    let mut output = String::new();
    let mut pending: Vec<(std::path::PathBuf, usize)> = font_folders()
        .into_iter()
        .map(|folder| (folder, 0))
        .collect();
    while let Some((folder, depth)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && depth < 3 {
                pending.push((path, depth + 1));
                continue;
            }
            let extension = path
                .extension()
                .map(|extension| extension.to_string_lossy().to_ascii_lowercase());
            if !kind.is_file()
                || !matches!(extension.as_deref(), Some("ttf" | "otf" | "ttc" | "otc"))
            {
                continue;
            }
            let Some(file) = path.to_str().filter(|file| !file.contains(['\t', '\n'])) else {
                continue;
            };
            for index in 0..collection_faces(&path) {
                output.push_str(&format!("{file}\t{index}\n"));
                if output.len() > MAX_OUTPUT {
                    return Err(
                        "Local font inventory output limit reached; bundled Lato remains available",
                    );
                }
            }
        }
    }
    Ok(output.into_bytes())
}

/// Faces in one font file: a TrueType collection's count, else one.
#[cfg(not(target_os = "linux"))]
fn collection_faces(path: &std::path::Path) -> u32 {
    let mut header = [0u8; 12];
    let read = std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut header));
    if read.is_ok() && header[..4] == *b"ttcf" {
        u32::from_be_bytes([header[8], header[9], header[10], header[11]]).min(256)
    } else {
        1
    }
}

#[cfg(target_os = "macos")]
fn font_folders() -> Vec<std::path::PathBuf> {
    let mut folders = vec![
        std::path::PathBuf::from("/System/Library/Fonts"),
        std::path::PathBuf::from("/Library/Fonts"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        folders.push(std::path::Path::new(&home).join("Library/Fonts"));
    }
    folders
}

#[cfg(windows)]
fn font_folders() -> Vec<std::path::PathBuf> {
    let mut folders = Vec::new();
    if let Some(windows) = std::env::var_os("WINDIR") {
        folders.push(std::path::Path::new(&windows).join("Fonts"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        folders.push(std::path::Path::new(&local).join("Microsoft\\Windows\\Fonts"));
    }
    folders
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bundled() -> Face {
        Face::new(FontFaceInput {
            bytes: include_bytes!("../../../assets/fonts/Lato-Regular.ttf").to_vec(),
            face_index: 0,
        })
        .unwrap()
    }
    #[test]
    fn inventory_deduplicates_identity_and_bounds_reports() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/fonts/Lato-Regular.ttf"
        );
        let output = format!("{path}\t0\n{path}\t0\n");
        let (faces, d) = inventory_from_output(
            vec![bundled()],
            InventoryDiagnostics::default(),
            output.as_bytes(),
        );
        assert_eq!(faces.len(), 1);
        assert_eq!(d.loaded_faces, 1);
        assert!(d.inventory_complete);
        let (_, d) = inventory_from_output(
            vec![bundled()],
            InventoryDiagnostics::default(),
            &vec![b'a'; MAX_OUTPUT + 1],
        );
        assert!(!d.inventory_complete);
        let lines = "malformed\n".repeat(MAX_FACES + 2);
        let (_, d) = inventory_from_output(
            vec![bundled()],
            InventoryDiagnostics::default(),
            lines.as_bytes(),
        );
        assert!(!d.inventory_complete);
        assert!(d.notices.len() <= 32);
        assert!(d.listed_records <= MAX_FACES + 1);
    }
    #[cfg(unix)]
    #[test]
    fn nonregular_and_resident_bound_reject_before_read() {
        assert_eq!(
            read_face("/dev/null", 0).unwrap_err(),
            "Non-regular local font path skipped"
        );
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/fonts/Lato-Regular.ttf"
        );
        assert!(read_face(path, MAX_FONT_BYTES).is_err());
        assert_eq!(read_face(path, 0).unwrap(), bundled().bytes);
    }
}
