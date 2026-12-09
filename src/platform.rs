//! The few places where Linux, macOS and Windows differ: local sockets, file
//! identity and owner-only permissions.
//!
//! On Unix, private files and directories are checked by owner and mode bits.
//! Windows has no mode bits; files Lasercraft creates live under the user's
//! profile (`%LOCALAPPDATA%`, `%APPDATA%`), whose inherited ACLs already
//! limit them to that user, so the owner-only checks accept them as they are.
use std::fs::Metadata;
use std::io;
use std::path::Path;

/// Local stream sockets: std's on Unix, AF_UNIX through `uds_windows` on
/// Windows 10 1803 and later.
#[cfg(unix)]
pub use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(windows)]
pub use uds_windows::{UnixListener, UnixStream};

/// The effective user id; on Windows a constant, as ownership is the ACL's job.
#[cfg(unix)]
pub fn current_uid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}
#[cfg(windows)]
pub fn current_uid() -> u32 {
    0
}

/// True when only the current user can reach `metadata`'s file.
#[cfg(unix)]
pub fn owner_only(metadata: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    metadata.uid() == current_uid() && metadata.mode() & 0o077 == 0
}
#[cfg(windows)]
pub fn owner_only(_metadata: &Metadata) -> bool {
    true
}

/// True when the permission bits grant nothing to group or others. Unlike
/// [`owner_only`] this does not check the owner.
#[cfg(unix)]
pub fn private_mode(metadata: &Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o077 == 0
}
#[cfg(windows)]
pub fn private_mode(_metadata: &Metadata) -> bool {
    true
}

/// Restrict an existing file to its owner (mode 0600 on Unix).
#[cfg(unix)]
pub fn restrict_to_owner(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}
#[cfg(windows)]
pub fn restrict_to_owner(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// Create one directory that only its owner can enter (mode 0700 on Unix).
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(windows)]
    std::fs::create_dir(path)
}

/// True for a local socket file. Windows AF_UNIX sockets are reparse points,
/// which std reports as plain files.
#[cfg(unix)]
pub fn is_socket(metadata: &Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt;
    metadata.file_type().is_socket()
}
#[cfg(windows)]
pub fn is_socket(metadata: &Metadata) -> bool {
    // An AF_UNIX socket is a reparse point (IO_REPARSE_TAG_AF_UNIX) that is
    // neither a directory nor a symbolic link; std reports it as a plain file,
    // so test the attribute. Connecting afterwards proves it is a live socket.
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        && !metadata.is_dir()
        && !metadata.file_type().is_symlink()
}

/// True when the file has more than one name.
#[cfg(unix)]
pub fn has_hard_links(metadata: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    metadata.nlink() != 1
}
#[cfg(windows)]
pub fn has_hard_links(_metadata: &Metadata) -> bool {
    // The link count needs a file handle on Windows; std does not expose it.
    false
}

/// What identifies one file on disk and when it last changed. Two equal
/// stamps mean the same, unchanged file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileStamp {
    identity: (u64, u64),
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl FileStamp {
    #[cfg(unix)]
    pub fn of(m: &Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            identity: (m.dev(), m.ino()),
            size: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }
    #[cfg(windows)]
    pub fn of(m: &Metadata) -> Self {
        use std::os::windows::fs::MetadataExt;
        // The volume serial and file index are unstable in std; the creation
        // time stands in for identity, as a replaced file gets a new one.
        Self {
            identity: (m.creation_time(), 0),
            size: m.len(),
            modified: (m.last_write_time() as i64, 0),
            changed: (m.last_write_time() as i64, 0),
        }
    }

    /// True when both name the same file, whatever its contents.
    pub fn same_file(&self, other: &Self) -> bool {
        self.identity == other.identity
    }
}

/// True when `a` and `b` describe the same file on disk.
pub fn same_file(a: &Metadata, b: &Metadata) -> bool {
    FileStamp::of(a).same_file(&FileStamp::of(b))
}

/// Refuse a socket peer that runs as another user. Windows AF_UNIX has no
/// peer credentials; the socket file's ACL limits who can connect.
#[cfg(target_os = "linux")]
pub fn check_peer(stream: &UnixStream) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: cred and len are valid for writes of the sizes given.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    };
    if result != 0
        || len as usize != std::mem::size_of::<libc::ucred>()
        || cred.uid != current_uid()
    {
        return Err(io::Error::other("Session peer is not the current user"));
    }
    Ok(())
}
#[cfg(all(unix, not(target_os = "linux")))]
pub fn check_peer(stream: &UnixStream) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let mut uid = 0;
    let mut gid = 0;
    // SAFETY: uid and gid are valid for writes.
    let result = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    if result != 0 || uid != current_uid() {
        return Err(io::Error::other("Session peer is not the current user"));
    }
    Ok(())
}
#[cfg(windows)]
pub fn check_peer(_stream: &UnixStream) -> io::Result<()> {
    Ok(())
}

/// The per-user base folder for application data when `XDG_DATA_HOME` is
/// unset: `~/.local/share`, or `%LOCALAPPDATA%` on Windows.
pub fn default_data_home() -> Option<std::path::PathBuf> {
    #[cfg(unix)]
    return home_child(".local/share");
    #[cfg(windows)]
    return absolute_var("LOCALAPPDATA");
}

/// The per-user base folder for settings when `XDG_CONFIG_HOME` is unset:
/// `~/.config`, or `%APPDATA%` on Windows.
pub fn default_config_home() -> Option<std::path::PathBuf> {
    #[cfg(unix)]
    return home_child(".config");
    #[cfg(windows)]
    return absolute_var("APPDATA");
}

#[cfg(unix)]
fn home_child(child: &str) -> Option<std::path::PathBuf> {
    absolute_var("HOME").map(|home| home.join(child))
}

fn absolute_var(name: &str) -> Option<std::path::PathBuf> {
    std::env::var_os(name)
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// Seconds east of UTC for the local time zone at `unix_seconds`.
pub fn utc_offset_seconds(unix_seconds: i64) -> Option<i64> {
    use chrono::{Local, Offset, TimeZone};
    let utc = chrono::DateTime::from_timestamp(unix_seconds, 0)?.naive_utc();
    Some(
        Local
            .offset_from_utc_datetime(&utc)
            .fix()
            .local_minus_utc()
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_socket_accepts_a_bound_socket_and_rejects_files_and_folders() {
        // Socket paths are limited to about 100 bytes, so keep the folder short.
        let base = if cfg!(unix) {
            std::path::PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        };
        let dir = base.join(format!(
            "lc-sock-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let socket = dir.join("s.sock");
        let file = dir.join("plain");
        let listener = UnixListener::bind(&socket).unwrap();
        std::fs::write(&file, b"x").unwrap();
        let kind = |path: &Path| is_socket(&std::fs::symlink_metadata(path).unwrap());
        assert!(kind(&socket));
        assert!(!kind(&file));
        assert!(!kind(&dir));
        drop(listener);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
