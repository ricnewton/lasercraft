//! Process-lifetime ownership of one application database's device work.
//!
//! This is a cooperative OS lock, not a SQLite transaction or device authority.
//! The parent directory must be trusted: another program can defeat a path-based
//! lock by replacing/unlinking its file. We never unlink the lockfile.
use std::fs::{self, File, Metadata, OpenOptions};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct ApplicationLease {
    database: PathBuf,
    // Holding the descriptor holds the OS lock. No Clone: share this via Arc.
    _lock: File,
}

impl ApplicationLease {
    pub fn acquire(database: &Path) -> Result<Self, super::StorageError> {
        let name = database
            .file_name()
            .ok_or("Database path needs a filename")?;
        let parent = database
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent).map_err(|e| format!("Cannot create database directory: {e}"))?;
        let parent = parent
            .canonicalize()
            .map_err(|e| format!("Cannot resolve database directory: {e}"))?;
        let database = parent.join(name);
        validate_file(&database, true)?;
        let mut lock_name = name.to_os_string();
        lock_name.push(".owner.lock");
        let lock_path = parent.join(lock_name);
        validate_file(&lock_path, true)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| format!("Cannot open application lease: {e}"))?;
        let opened = lock
            .metadata()
            .map_err(|e| format!("Cannot inspect application lease: {e}"))?;
        let named = validate_file(&lock_path, false)?.ok_or("Application lease disappeared")?;
        if !same_file(&opened, &named) {
            return Err("Application lease changed while opening".into());
        }
        lock.try_lock().map_err(|e| {
            format!("Application database is already owned or cannot be locked: {e}")
        })?;
        // The winning process may have created the database since our first check.
        validate_file(&database, true)?;
        let named = validate_file(&lock_path, false)?.ok_or("Application lease disappeared")?;
        if !same_file(&opened, &named) {
            return Err("Application lease changed while locking".into());
        }
        Ok(Self {
            database,
            _lock: lock,
        })
    }

    /// Canonical parent plus validated database filename; use this for all I/O.
    pub fn database(&self) -> &Path {
        &self.database
    }
}

fn validate_file(path: &Path, missing_ok: bool) -> Result<Option<Metadata>, super::StorageError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if missing_ok && error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => {
            return Err(format!("Cannot inspect application storage path: {error}").into());
        }
    };
    if !metadata.file_type().is_file() {
        return Err("Application database and lease must be regular files, not symlinks".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err("Application database and lease must not have hard links".into());
        }
    }
    Ok(Some(metadata))
}

#[cfg(unix)]
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(_a: &Metadata, _b: &Metadata) -> bool {
    // std exposes no portable file identity. Directory replacement remains
    // outside the trusted-directory contract on these platforms.
    true
}
