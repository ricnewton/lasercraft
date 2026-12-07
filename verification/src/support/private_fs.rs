//! Owner-only modes for files and folders that tests create. Off Unix the
//! modes are no-ops: Windows has no mode bits and the user's profile ACL
//! already keeps the files private.
#[cfg(unix)]
pub use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

#[cfg(not(unix))]
pub trait OpenOptionsExt {
    fn mode(&mut self, mode: u32) -> &mut Self;
}
#[cfg(not(unix))]
impl OpenOptionsExt for std::fs::OpenOptions {
    fn mode(&mut self, _mode: u32) -> &mut Self {
        self
    }
}

#[cfg(not(unix))]
pub trait DirBuilderExt {
    fn mode(&mut self, mode: u32) -> &mut Self;
}
#[cfg(not(unix))]
impl DirBuilderExt for std::fs::DirBuilder {
    fn mode(&mut self, _mode: u32) -> &mut Self {
        self
    }
}
