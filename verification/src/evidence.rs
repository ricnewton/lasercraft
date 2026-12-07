//! Where verification tools may write run evidence (screenshots, traces,
//! receipts): under `target/` or `$CARGO_TARGET_DIR`, never into the source
//! tree. CI uploads run evidence as artefacts; the historical evidence lives in
//! the private lasercraft-evidence repository (see `docs/evidence-index.md`).
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

/// Refuses an evidence path inside the repository but outside `target/`.
/// Paths outside the repository, such as a separate `$CARGO_TARGET_DIR`, are
/// accepted.
pub fn ensure_evidence_path(path: impl AsRef<Path>) -> io::Result<()> {
    check(&repository_root()?, path.as_ref())
}

/// Creates an evidence directory (and its parents) after [`ensure_evidence_path`].
pub fn create_evidence_dir(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    ensure_evidence_path(path)?;
    fs::create_dir_all(path)
}

fn repository_root() -> io::Result<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| io::Error::other("verification crate has no parent directory"))?
        .canonicalize()
}

fn check(root: &Path, path: &Path) -> io::Result<()> {
    let resolved = resolve(path)?;
    if resolved.starts_with(root) && !resolved.starts_with(root.join("target")) {
        return Err(io::Error::other(format!(
            "run evidence must go under target/ or $CARGO_TARGET_DIR, not into the source tree: {}",
            path.display()
        )));
    }
    Ok(())
}

/// Resolves symlinks in the longest existing ancestor and appends the rest.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    let mut existing = std::path::absolute(path)?;
    let mut tail = Vec::new();
    while fs::symlink_metadata(&existing).is_err() {
        match existing.components().next_back() {
            Some(Component::Normal(name)) => tail.push(name.to_owned()),
            _ => {
                return Err(io::Error::other(format!(
                    "evidence path must not use . or .. below a missing directory: {}",
                    path.display()
                )));
            }
        }
        existing.pop();
    }
    let mut resolved = existing.canonicalize()?;
    resolved.extend(tail.iter().rev());
    Ok(resolved)
}

/// A run's evidence directory, kept only when the run fails: dropped without
/// a panic in flight, it is deleted, so passing runs leave nothing behind.
pub struct RunDir(PathBuf);

impl RunDir {
    pub fn create(path: PathBuf) -> io::Result<Self> {
        create_evidence_dir(&path)?;
        Ok(Self(path))
    }
}

impl std::ops::Deref for RunDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for RunDir {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_inside_source_tree_is_refused() {
        let root = repository_root().unwrap();
        for path in [
            root.join("docs/new-run-20261205"),
            root.join("tests/fixtures/new-run"),
            root.join("verification/new-run"),
            root.join("new-run"),
            root.join("target/../docs/new-run"),
        ] {
            assert!(ensure_evidence_path(&path).is_err(), "{}", path.display());
        }
    }

    #[test]
    fn evidence_under_target_or_outside_repository_is_accepted() {
        let root = repository_root().unwrap();
        for path in [
            root.join("target/native-e2e/runs/new-run"),
            root.join("target"),
            PathBuf::from("/nonexistent-lasercraft-evidence/run"),
        ] {
            ensure_evidence_path(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
        if let Some(target) = std::env::var_os("CARGO_TARGET_DIR") {
            ensure_evidence_path(Path::new(&target).join("evidence/run")).unwrap();
        }
    }
}
