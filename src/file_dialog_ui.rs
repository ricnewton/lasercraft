//! Native file choosers.
//!
//! On Linux, GPUI's own prompts cannot set a start folder for Open, filter by
//! file type or tell a cancelled dialog from a failed one, so Studio talks to
//! the `org.freedesktop.portal.FileChooser` portal directly. macOS and Windows
//! use GPUI's prompts, which open the system's own panels.

#[cfg(target_os = "linux")]
use ashpd::WindowIdentifier;
#[cfg(target_os = "linux")]
use ashpd::desktop::ResponseError;
#[cfg(target_os = "linux")]
use ashpd::desktop::file_chooser::{FileFilter, SelectedFiles};
#[cfg(target_os = "linux")]
use gpui_kit::AnyWindowHandle;
use gpui_kit::AsyncApp;
#[cfg(target_os = "linux")]
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use std::path::{Path, PathBuf};

/// Extension of Lasercraft project files.
pub(super) const PROJECT_EXTENSION: &str = "lcraft";

#[cfg(target_os = "linux")]
pub(super) const NO_PORTAL_MESSAGE: &str = "Can't open a file chooser. Install xdg-desktop-portal and xdg-desktop-portal-gtk (or your desktop's portal), then try again";

/// Everything Import accepts: vector artwork, then bitmaps.
pub(super) const IMPORT_EXTENSIONS: [&str; 8] =
    ["svg", "dxf", "pdf", "ai", "png", "jpg", "jpeg", "webp"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Chooser {
    OpenProject,
    SaveProject,
    ExportSvg,
    ImportImage,
    ImportCsv,
}

impl Chooser {
    #[cfg(target_os = "linux")]
    fn title(self) -> &'static str {
        match self {
            Self::OpenProject => "Open project",
            Self::SaveProject => "Save project",
            Self::ExportSvg => "Export SVG",
            Self::ImportImage => "Import",
            Self::ImportCsv => "Import CSV data",
        }
    }

    #[cfg(target_os = "linux")]
    fn accept_label(self) -> &'static str {
        match self {
            Self::OpenProject => "Open",
            Self::SaveProject => "Save",
            Self::ExportSvg => "Export",
            Self::ImportImage | Self::ImportCsv => "Import",
        }
    }

    #[cfg(target_os = "linux")]
    fn filter(self) -> FileFilter {
        match self {
            Self::OpenProject => FileFilter::new("Projects (Lasercraft, xTool Studio .xs)")
                .glob("*.lcraft")
                .glob("*.xs"),
            Self::SaveProject => FileFilter::new("Lasercraft project (.lcraft)").glob("*.lcraft"),
            Self::ExportSvg => FileFilter::new("SVG image (.svg)").glob("*.svg"),
            Self::ImportImage => IMPORT_EXTENSIONS.iter().fold(
                FileFilter::new("Artwork and images (SVG, DXF, PDF, AI, PNG, JPEG, WebP)"),
                |filter, extension| filter.glob(&format!("*.{extension}")),
            ),
            Self::ImportCsv => FileFilter::new("CSV data (.csv)").glob("*.csv"),
        }
    }

    /// The extension a chosen save path must end with.
    fn required_extension(self) -> Option<&'static str> {
        match self {
            Self::SaveProject => Some(PROJECT_EXTENSION),
            Self::ExportSvg => Some("svg"),
            Self::OpenProject | Self::ImportImage | Self::ImportCsv => None,
        }
    }
}

/// Where a chooser starts: next to the current project, else the user's
/// Documents folder, else their home folder.
pub(super) fn start_folder(current_project: Option<&str>) -> PathBuf {
    current_project
        .and_then(|path| Path::new(path).parent())
        .filter(|parent| parent.is_absolute() && parent.is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| default_folder(dirs::document_dir(), dirs::home_dir()))
}

fn default_folder(documents: Option<PathBuf>, home: Option<PathBuf>) -> PathBuf {
    documents
        .filter(|path| path.is_dir())
        .or(home)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// Appends `extension` unless the file name already ends with it.
pub(super) fn with_extension(path: PathBuf, extension: &str) -> PathBuf {
    if path
        .extension()
        .is_some_and(|current| current.eq_ignore_ascii_case(extension))
    {
        return path;
    }
    let mut name = path.into_os_string();
    name.push(".");
    name.push(extension);
    PathBuf::from(name)
}

#[cfg(target_os = "linux")]
/// Plain-language text for a chooser that failed to open or finish.
pub(super) fn failure_message(error: &ashpd::Error) -> String {
    match error {
        ashpd::Error::PortalNotFound(_) | ashpd::Error::Zbus(_) | ashpd::Error::NoResponse => {
            NO_PORTAL_MESSAGE.into()
        }
        ashpd::Error::Response(ResponseError::Other) => {
            "The file chooser closed unexpectedly. Check that your desktop portal is working, then try again".into()
        }
        error => format!("The file chooser failed: {error}"),
    }
}

/// Adds the chooser's required extension. The portal only confirms replacing
/// the name the user typed, so a bare `Coasters` that becomes an existing
/// `Coasters.lcraft` comes back as `Err` with that path to ask about again.
fn normalised(chooser: Chooser, chosen: PathBuf) -> Result<PathBuf, PathBuf> {
    let Some(extension) = chooser.required_extension() else {
        return Ok(chosen);
    };
    let path = with_extension(chosen.clone(), extension);
    if path != chosen && path.exists() {
        Err(path)
    } else {
        Ok(path)
    }
}

/// Shows `chooser` over the active window. `Ok(None)` means the user cancelled.
pub(super) async fn choose(
    chooser: Chooser,
    mut folder: PathBuf,
    mut suggested_name: Option<String>,
    cx: &mut AsyncApp,
) -> Result<Option<PathBuf>, String> {
    loop {
        let Some(chosen) = choose_once(chooser, &folder, suggested_name.as_deref(), cx).await?
        else {
            return Ok(None);
        };
        match normalised(chooser, chosen) {
            Ok(path) => return Ok(Some(path)),
            // Show the full name so the portal asks before replacing it.
            Err(existing) => {
                folder = existing.parent().map(Path::to_path_buf).unwrap_or(folder);
                suggested_name = existing
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned());
            }
        }
    }
}

#[cfg(target_os = "linux")]
async fn choose_once(
    chooser: Chooser,
    folder: &Path,
    suggested_name: Option<&str>,
    cx: &mut AsyncApp,
) -> Result<Option<PathBuf>, String> {
    let identifier = match cx.update(|cx| cx.active_window()) {
        Some(window) => parent_identifier(window, cx).await,
        None => None,
    };
    let result = match chooser {
        Chooser::OpenProject | Chooser::ImportImage | Chooser::ImportCsv => {
            SelectedFiles::open_file()
                .identifier(identifier)
                .title(chooser.title())
                .accept_label(chooser.accept_label())
                .modal(true)
                .multiple(false)
                .filter(chooser.filter())
                .current_folder::<&Path>(folder)
                .map_err(|error| failure_message(&error))?
                .send()
                .await
        }
        Chooser::SaveProject | Chooser::ExportSvg => {
            SelectedFiles::save_file()
                .identifier(identifier)
                .title(chooser.title())
                .accept_label(chooser.accept_label())
                .modal(true)
                .filter(chooser.filter())
                .current_name(suggested_name)
                .current_folder::<&Path>(folder)
                .map_err(|error| failure_message(&error))?
                .send()
                .await
        }
    };
    let selected = match result.and_then(|request| request.response()) {
        Ok(selected) => selected,
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => return Ok(None),
        Err(error) => {
            eprintln!("file chooser: {error}");
            return Err(failure_message(&error));
        }
    };
    let Some(path) = selected
        .uris()
        .first()
        .and_then(|uri| url::Url::parse(uri.as_str()).ok())
        .and_then(|uri| uri.to_file_path().ok())
    else {
        return Err("Choose a file on this computer".into());
    };
    Ok(Some(path))
}

#[cfg(target_os = "linux")]
async fn parent_identifier(window: AnyWindowHandle, cx: &mut AsyncApp) -> Option<WindowIdentifier> {
    let (window, display) = window
        .update(cx, |_, window, _| {
            let handle = window.window_handle().ok()?.as_raw();
            Some((handle, window.display_handle().ok().map(|d| d.as_raw())))
        })
        .ok()
        .flatten()?;
    WindowIdentifier::from_raw_handle(&window, display.as_ref()).await
}

/// GPUI's prompts: the system's own Open and Save panels.
#[cfg(not(target_os = "linux"))]
async fn choose_once(
    chooser: Chooser,
    folder: &Path,
    suggested_name: Option<&str>,
    cx: &mut AsyncApp,
) -> Result<Option<PathBuf>, String> {
    let chosen = match chooser {
        Chooser::OpenProject | Chooser::ImportImage | Chooser::ImportCsv => {
            let options = gpui_kit::PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: None,
            };
            cx.update(|cx| cx.prompt_for_paths(options))
                .await
                .map(|chosen| chosen.map(|paths| paths.and_then(|paths| paths.into_iter().next())))
        }
        Chooser::SaveProject | Chooser::ExportSvg => {
            cx.update(|cx| cx.prompt_for_new_path(folder, suggested_name))
                .await
        }
    };
    match chosen {
        Ok(Ok(path)) => Ok(path),
        Ok(Err(error)) => Err(format!("The file chooser failed: {error}")),
        Err(_) => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_folder_prefers_documents_then_home() {
        let documents = std::env::temp_dir();
        let home = PathBuf::from("/home/someone");
        assert_eq!(
            default_folder(Some(documents.clone()), Some(home.clone())),
            documents
        );
        let missing = documents.join("lasercraft-missing-documents-folder");
        assert_eq!(
            default_folder(Some(missing), Some(home.clone())),
            home.clone()
        );
        assert_eq!(default_folder(None, Some(home.clone())), home);
        assert_eq!(default_folder(None, None), PathBuf::from("/"));
    }

    #[test]
    fn start_folder_follows_a_saved_project() {
        let folder = std::env::temp_dir();
        let project = folder.join("Coasters.lcraft");
        assert_eq!(start_folder(project.to_str()), folder);
        assert_ne!(start_folder(Some("Coasters.lcraft")), PathBuf::from(""));
    }

    #[test]
    fn save_paths_get_the_expected_extension() {
        let lcraft = |path: &str| with_extension(PathBuf::from(path), PROJECT_EXTENSION);
        assert_eq!(lcraft("/d/Coasters"), PathBuf::from("/d/Coasters.lcraft"));
        assert_eq!(
            lcraft("/d/Coasters.lcraft"),
            PathBuf::from("/d/Coasters.lcraft")
        );
        assert_eq!(
            lcraft("/d/Coasters.LCRAFT"),
            PathBuf::from("/d/Coasters.LCRAFT")
        );
        assert_eq!(
            lcraft("/d/Coasters.v2"),
            PathBuf::from("/d/Coasters.v2.lcraft")
        );
        assert_eq!(
            with_extension(PathBuf::from("/d/cut"), "svg"),
            PathBuf::from("/d/cut.svg")
        );
        assert_eq!(Chooser::SaveProject.required_extension(), Some("lcraft"));
        assert_eq!(Chooser::ExportSvg.required_extension(), Some("svg"));
        assert_eq!(Chooser::OpenProject.required_extension(), None);
    }

    #[test]
    fn a_bare_name_that_would_replace_a_project_is_asked_about_again() {
        let folder = std::env::temp_dir().join(format!("lasercraft-clash-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let existing = folder.join("Coasters.lcraft");
        std::fs::write(&existing, "{}").unwrap();
        let bare = folder.join("Coasters");
        assert_eq!(
            normalised(Chooser::SaveProject, bare),
            Err(existing.clone())
        );
        // Choosing the full name means the portal already asked.
        assert_eq!(
            normalised(Chooser::SaveProject, existing.clone()),
            Ok(existing)
        );
        let fresh = folder.join("Trivet");
        assert_eq!(
            normalised(Chooser::SaveProject, fresh.clone()),
            Ok(folder.join("Trivet.lcraft"))
        );
        assert_eq!(normalised(Chooser::OpenProject, fresh.clone()), Ok(fresh));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn choosers_filter_by_file_type() {
        assert_eq!(
            Chooser::OpenProject.filter().pattern_filters(),
            ["*.lcraft", "*.xs"]
        );
        assert_eq!(
            Chooser::ImportImage.filter().pattern_filters(),
            [
                "*.svg", "*.dxf", "*.pdf", "*.ai", "*.png", "*.jpg", "*.jpeg", "*.webp"
            ]
        );
        assert_eq!(Chooser::ImportImage.title(), "Import");
        assert_eq!(Chooser::ImportImage.accept_label(), "Import");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn missing_portal_is_reported_in_plain_language() {
        let missing = ashpd::Error::PortalNotFound(
            ashpd::zbus::names::OwnedInterfaceName::try_from("org.freedesktop.portal.FileChooser")
                .unwrap(),
        );
        assert_eq!(failure_message(&missing), NO_PORTAL_MESSAGE);
        assert_eq!(
            failure_message(&ashpd::Error::NoResponse),
            NO_PORTAL_MESSAGE
        );
        assert!(!failure_message(&ashpd::Error::Response(ResponseError::Other)).is_empty());
    }
}
