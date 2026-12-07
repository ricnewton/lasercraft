//! Nonblocking native Linux file selection; the caller owns document guards.
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

pub struct SvgFileDialog {
    child: Child,
}

impl SvgFileDialog {
    pub fn open_artwork() -> Result<Self, String> {
        Self::launch(
            "Import SVG or image",
            "--getopenfilename",
            ".",
            "*.svg *.png|SVG or PNG artwork (*.svg *.png)",
        )
    }
    pub fn open_project() -> Result<Self, String> {
        Self::launch(
            "Open Lasercraft project",
            "--getopenfilename",
            ".",
            "*.json *.lcraft|Lasercraft projects (*.json *.lcraft)\n*|All files",
        )
    }
    pub fn save_project() -> Result<Self, String> {
        Self::launch(
            "Save Lasercraft project",
            "--getsavefilename",
            "drawing.lcraft",
            "*.lcraft *.json|Lasercraft projects (*.lcraft *.json)",
        )
    }
    fn launch(title: &str, mode: &str, initial: &str, filter: &str) -> Result<Self, String> {
        let child = Command::new("kdialog")
            .args(["--title", title, mode, initial, filter])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| {
                format!("Could not open the file chooser (requires kdialog): {error}")
            })?;
        Ok(Self { child })
    }

    /// None means the chooser is still open. A completed cancellation has no path.
    pub fn poll(&mut self) -> Option<Result<Option<PathBuf>, String>> {
        let status = match self.child.try_wait() {
            Ok(None) => return None,
            Ok(Some(status)) => status,
            Err(error) => return Some(Err(format!("File chooser failed: {error}"))),
        };
        if status.code() == Some(1) {
            return Some(Ok(None));
        }
        if !status.success() {
            return Some(Err("File chooser exited unsuccessfully".into()));
        }
        let Some(stdout) = self.child.stdout.take() else {
            return Some(Err("File chooser returned no output".into()));
        };
        let mut bytes = Vec::new();
        if let Err(error) = stdout.take(4097).read_to_end(&mut bytes) {
            return Some(Err(format!("Could not read selected path: {error}")));
        }
        Some(selected_path(&bytes).map(Some))
    }
}

impl Drop for SvgFileDialog {
    fn drop(&mut self) {
        // Closing the editor must not leave a detached chooser behind.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn selected_path(bytes: &[u8]) -> Result<PathBuf, String> {
    if bytes.len() > 4096 {
        return Err("Selected path exceeds the supported length".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "Selected path is not UTF-8".to_string())?;
    let value = text.strip_suffix('\n').unwrap_or(text);
    if value.is_empty() || value.contains(['\n', '\r', '\0']) {
        return Err("File chooser returned an invalid local path".into());
    }
    let path = PathBuf::from(value);
    if !path.is_absolute() {
        return Err("File chooser must return an absolute local path".into());
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_spaces_and_rejects_non_local_or_multiline_output() {
        assert_eq!(
            selected_path(b"/tmp/ a file .svg \n").unwrap(),
            PathBuf::from("/tmp/ a file .svg ")
        );
        for bad in [
            b"".as_slice(),
            b"relative.svg\n",
            b"https://example.test/a.svg\n",
            b"/tmp/a\n/tmp/b\n",
            b"/tmp/\0a",
            b"/tmp/\xff",
        ] {
            assert!(selected_path(bad).is_err());
        }
        assert!(selected_path(&vec![b'a'; 4097]).is_err());
    }
}
