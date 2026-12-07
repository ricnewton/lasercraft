//! Shared private input and no-overwrite evidence handling for qualification examples.

use serde::de::DeserializeOwned;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
#[cfg(target_os = "linux")]
use std::{
    ffi::CString,
    io::Write,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::ffi::OsStrExt,
    },
};

const MAX_CONFIG_BYTES: u64 = 16_384;

pub fn read_config<T: DeserializeOwned>(path: &Path) -> Result<T, &'static str> {
    let bytes = read_private_bytes(path, MAX_CONFIG_BYTES)?;
    serde_json::from_slice(&bytes).map_err(|_| "invalid configuration JSON")
}

/// Read one private regular file snapshot with an explicit caller-selected cap.
/// Hash and parse this returned buffer without reopening its pathname.
pub fn read_private_bytes(path: &Path, max_bytes: u64) -> Result<Vec<u8>, &'static str> {
    if max_bytes == 0 || max_bytes == u64::MAX {
        return Err("invalid private file size limit");
    }
    let before = fs::symlink_metadata(path).map_err(|_| "configuration file unavailable")?;
    if !before.file_type().is_file() || before.file_type().is_symlink() {
        return Err("configuration must be a regular file");
    }
    let file = File::open(path).map_err(|_| "configuration file unavailable")?;
    let metadata = file
        .metadata()
        .map_err(|_| "configuration file unavailable")?;
    if before.dev() != metadata.dev() || before.ino() != metadata.ino() {
        return Err("configuration changed while opening");
    }
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err("configuration must have private permissions");
    }
    if metadata.len() > max_bytes {
        return Err("configuration exceeds size limit");
    }
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "configuration read failed")?;
    if bytes.len() as u64 > max_bytes {
        return Err("configuration exceeds size limit");
    }
    Ok(bytes)
}

pub fn parse_pin(hex: &str) -> Result<[u8; 32], &'static str> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return Err("leaf SHA-256 pin must be 64 hexadecimal characters");
    }
    let mut pin = [0u8; 32];
    for (i, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
        let high = (pair[0] as char)
            .to_digit(16)
            .ok_or("leaf SHA-256 pin is not hexadecimal")?;
        let low = (pair[1] as char)
            .to_digit(16)
            .ok_or("leaf SHA-256 pin is not hexadecimal")?;
        pin[i] = ((high << 4) | low) as u8;
    }
    Ok(pin)
}

pub fn output_state(requested: bool, warning: Option<&'static str>) -> &'static str {
    if !requested {
        "not_requested"
    } else if warning.is_some() {
        "failed"
    } else {
        "saved"
    }
}

/// Anonymous, FD-bound reservation: no replaceable pathname exists before commit.
/// Non-Linux Unix platforms fail closed because this exact primitive is required.
pub struct RawReservation {
    #[cfg(target_os = "linux")]
    parent: File,
    #[cfg(target_os = "linux")]
    file: File,
    #[cfg(target_os = "linux")]
    basename: CString,
}

impl RawReservation {
    pub fn new(path: &Path) -> Result<Self, &'static str> {
        validate_output_destination(path)?;
        #[cfg(not(target_os = "linux"))]
        {
            let _ = path;
            Err("anonymous raw output unsupported")
        }
        #[cfg(target_os = "linux")]
        {
            let parent = path.parent().ok_or("invalid raw output path")?;
            let basename = CString::new(
                path.file_name()
                    .ok_or("invalid raw output path")?
                    .as_bytes(),
            )
            .map_err(|_| "invalid raw output path")?;
            let parent_name = CString::new(parent.as_os_str().as_bytes())
                .map_err(|_| "invalid raw output path")?;
            // SAFETY: the CString is NUL terminated and the returned FD is owned below.
            let parent_fd = unsafe {
                libc::open(
                    parent_name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
                )
            };
            if parent_fd < 0 {
                return Err("raw output creation failed");
            }
            // SAFETY: open returned a uniquely owned descriptor.
            let parent = unsafe { File::from_raw_fd(parent_fd) };
            let dot = c".";
            // SAFETY: dirfd remains alive; O_TMPFILE creates an anonymous inode.
            let file_fd = unsafe {
                libc::openat(
                    parent.as_raw_fd(),
                    dot.as_ptr(),
                    libc::O_TMPFILE | libc::O_WRONLY | libc::O_CLOEXEC,
                    0o600,
                )
            };
            if file_fd < 0 {
                return Err("anonymous raw output unavailable");
            }
            // SAFETY: openat returned a uniquely owned descriptor.
            let file = unsafe { File::from_raw_fd(file_fd) };
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|_| "raw output creation failed")?;
            // Publication uses procfs to resolve this still-open anonymous inode.
            // Fail before networking when that route is unavailable or unexpected.
            let held = file.metadata().map_err(|_| "raw output creation failed")?;
            let source = fs::metadata(format!("/proc/self/fd/{}", file.as_raw_fd()))
                .map_err(|_| "anonymous raw output unavailable")?;
            if !source.is_file()
                || source.dev() != held.dev()
                || source.ino() != held.ino()
                || source.permissions().mode() & 0o777 != 0o600
            {
                return Err("anonymous raw output unavailable");
            }
            Ok(Self {
                parent,
                file,
                basename,
            })
        }
    }

    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    pub fn commit(mut self, bytes: &[u8]) -> Result<(), &'static str> {
        #[cfg(not(target_os = "linux"))]
        {
            let _ = bytes;
            Err("anonymous raw output unsupported")
        }
        #[cfg(target_os = "linux")]
        {
            self.file
                .write_all(bytes)
                .and_then(|_| self.file.sync_all())
                .map_err(|_| "raw output write failed")?;
            let source = CString::new(format!("/proc/self/fd/{}", self.file.as_raw_fd()))
                .map_err(|_| "raw output creation failed")?;
            // SAFETY: both C strings are NUL terminated. The source FD and
            // destination directory FD stay alive through linkat. EEXIST never overwrites.
            let status = unsafe {
                libc::linkat(
                    libc::AT_FDCWD,
                    source.as_ptr(),
                    self.parent.as_raw_fd(),
                    self.basename.as_ptr(),
                    libc::AT_SYMLINK_FOLLOW,
                )
            };
            if status != 0 {
                return Err(
                    if std::io::Error::last_os_error().kind() == std::io::ErrorKind::AlreadyExists {
                        "raw output already exists"
                    } else {
                        "raw output creation failed"
                    },
                );
            }
            self.parent
                .sync_all()
                .map_err(|_| "raw output creation failed")
        }
    }
}

fn validate_output_destination(path: &Path) -> Result<(), &'static str> {
    if !path.is_absolute() {
        return Err("raw output path must be absolute");
    }
    let parent = path.parent().ok_or("invalid raw output path")?;
    if path.file_name().is_none() || !parent.is_dir() {
        return Err("invalid raw output path");
    }
    match fs::symlink_metadata(path) {
        Ok(_) => Err("raw output already exists"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("raw output creation failed"),
    }
}
