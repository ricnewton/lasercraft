//! Bounded local document I/O. Files are replaced only after a complete write.
use crate::model::MAX_FILE_BYTES;
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// A local file could not be read or replaced.
#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("File exceeds {0} byte limit")]
    TooLarge(usize),
}
impl crate::ErrorCode for FileError {
    fn code(&self) -> &'static str {
        "file_error"
    }
}

pub fn read_document(path: impl AsRef<Path>) -> Result<Vec<u8>, FileError> {
    read_bounded(path, MAX_FILE_BYTES)
}

/// Project containers have a separate file budget; JSON admission stays bounded.
pub fn read_project(path: impl AsRef<Path>) -> Result<Vec<u8>, FileError> {
    read_bounded(path, crate::project::MAX_PROJECT_BYTES)
}

/// Vector artwork (SVG, DXF, PDF, AI); SVG has the largest limit and each
/// other format applies its own tighter one.
pub fn read_vector(path: impl AsRef<Path>) -> Result<Vec<u8>, FileError> {
    read_bounded(path, crate::svg_import::MAX_SVG_BYTES)
}

pub fn read_photo(path: impl AsRef<Path>) -> Result<Vec<u8>, FileError> {
    read_bounded(path, crate::bed_photo::MAX_PHOTO_FILE_BYTES)
}

pub fn read_bitmap(path: impl AsRef<Path>) -> Result<Vec<u8>, FileError> {
    read_bounded(path, crate::raster::MAX_PNG_BYTES)
}

fn read_bounded(path: impl AsRef<Path>, limit: usize) -> Result<Vec<u8>, FileError> {
    let mut file = File::open(path.as_ref())?;
    if file.metadata()?.len() > limit as u64 {
        return Err(FileError::TooLarge(limit));
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(FileError::TooLarge(limit));
    }
    Ok(bytes)
}

/// Explicit Project-save dependency. Calls run synchronously under the Session lock:
/// implementations must not reenter Session APIs or await Session-owned work.
/// This includes dropping a `SessionOwner` from a callback: owner destruction
/// drains workers that may need this same Session lock. Retain the owner outside
/// the callback and drop it only after the persistence call returns.
/// A failure must not fall back to another backend.
pub trait ProjectPersistence: Send + Sync {
    fn begin(&self, destination: &Path) -> io::Result<Box<dyn StagedProjectWrite>>;
}

/// One owned stage. Dropping an uncommitted stage must close and best-effort remove
/// its temporary file. Commit consumes the stage and must report success once the
/// destination is replaced; errors must occur before replacement. This contract
/// does not cover crash durability or cleanup failures.
pub trait StagedProjectWrite: Write + Send {
    fn sync_all(&mut self) -> io::Result<()>;
    fn commit(self: Box<Self>) -> io::Result<()>;
}

#[derive(Default)]
pub struct FilesystemProjectPersistence;

struct FilesystemStage {
    file: Option<File>,
    temporary: PathBuf,
    destination: PathBuf,
    committed: bool,
}

impl Write for FilesystemStage {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.file.as_mut().expect("uncommitted stage").write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().expect("uncommitted stage").flush()
    }
}
impl StagedProjectWrite for FilesystemStage {
    fn sync_all(&mut self) -> io::Result<()> {
        self.file.as_ref().expect("uncommitted stage").sync_all()
    }
    fn commit(mut self: Box<Self>) -> io::Result<()> {
        drop(self.file.take());
        fs::rename(&self.temporary, &self.destination)?;
        self.committed = true;
        Ok(())
    }
}
impl Drop for FilesystemStage {
    fn drop(&mut self) {
        drop(self.file.take());
        if !self.committed {
            // Preserve the existing best-effort cleanup contract.
            let _ = fs::remove_file(&self.temporary);
        }
    }
}
fn destination_parts(destination: &Path) -> io::Result<(&Path, &OsStr)> {
    if destination.as_os_str().is_empty() {
        return Err(io::Error::other("Enter an output path"));
    }
    let filename = destination
        .file_name()
        .ok_or_else(|| io::Error::other("Output path needs a file name"))?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Ok((parent, filename))
}

impl ProjectPersistence for FilesystemProjectPersistence {
    fn begin(&self, destination: &Path) -> io::Result<Box<dyn StagedProjectWrite>> {
        let (parent, filename) = destination_parts(destination)?;
        for _ in 0..10 {
            let mut name = filename.to_os_string();
            let nonce = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            name.push(format!(".tmp-{}-{nonce}", std::process::id()));
            let temporary = parent.join(name);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
            {
                Ok(file) => {
                    let stage = FilesystemStage {
                        file: Some(file),
                        temporary,
                        destination: destination.to_path_buf(),
                        committed: false,
                    };
                    // Saving over a project keeps its permissions. A directory's
                    // are not a file's (Windows refuses its attributes), and the
                    // rename refuses that destination anyway.
                    if let Ok(existing) = fs::metadata(destination)
                        && existing.is_file()
                    {
                        stage
                            .file
                            .as_ref()
                            .expect("new stage")
                            .set_permissions(existing.permissions())?;
                    }
                    return Ok(Box::new(stage));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other("Could not reserve a temporary file"))
    }
}

/// The single write/sync/commit algorithm, shared with ordinary file consumers.
/// Flush a directory's entries (a rename into it) to disk. Windows cannot
/// open a directory as a file, and NTFS journals renames itself.
pub fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return File::open(path)?.sync_all();
    #[cfg(windows)]
    {
        let _ = path;
        Ok(())
    }
}

pub fn write_atomic_with_project_persistence(
    persistence: &dyn ProjectPersistence,
    path: &Path,
    bytes: &[u8],
) -> Result<(), FileError> {
    destination_parts(path)?;
    let mut stage = persistence.begin(path)?;
    stage.write_all(bytes)?;
    stage.sync_all()?;
    Ok(stage.commit()?)
}

pub fn write_atomic(path: impl AsRef<Path>, bytes: &[u8]) -> Result<(), FileError> {
    write_atomic_with_project_persistence(&FilesystemProjectPersistence, path.as_ref(), bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn format_specific_read_limits_preserve_json_limit() {
        let path = std::env::temp_dir().join(format!(
            "lasercraft-format-limits-{}-{}",
            std::process::id(),
            TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let file = File::create(&path).unwrap();
        // Sparse files: a refusal reads nothing.
        file.set_len((MAX_FILE_BYTES + 1) as u64).unwrap();
        assert!(read_document(&path).is_err());
        file.set_len((crate::raster::MAX_PNG_BYTES + 1) as u64)
            .unwrap();
        assert!(read_bitmap(&path).is_err());
        file.set_len((crate::project::MAX_PROJECT_BYTES + 1) as u64)
            .unwrap();
        assert!(read_project(&path).is_err());
        file.set_len(1024).unwrap();
        assert_eq!(read_project(&path).unwrap().len(), 1024);
        drop(file);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn bounded_read_and_atomic_replace() {
        let dir = std::env::temp_dir().join(format!(
            "lasercraft-io-{}-{}",
            std::process::id(),
            TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("document.json");
        write_atomic(&path, b"old").unwrap();
        write_atomic(&path, b"new").unwrap();
        assert_eq!(read_document(&path).unwrap(), b"new");
        File::create(&path)
            .unwrap()
            .set_len((MAX_FILE_BYTES + 1) as u64)
            .unwrap();
        assert!(read_document(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn saving_over_a_private_file_keeps_it_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "lasercraft-io-mode-{}-{}",
            std::process::id(),
            TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("project.lcraft");
        fs::write(&path, b"old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        write_atomic(&path, b"new").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(fs::read(&path).unwrap(), b"new");
        fs::remove_dir_all(dir).unwrap();
    }
}
