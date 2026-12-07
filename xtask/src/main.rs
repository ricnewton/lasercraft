//! Repository maintenance tasks. Run with `cargo xtask <task>`.

use clap::{Parser, Subcommand};
use image::imageops::{self, FilterType};
use image::{ImageReader, Rgba, RgbaImage};
use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    task: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Install development-checkout launchers and icons for the current Linux user.
    InstallDesktop {
        /// Install into this data directory instead of $XDG_DATA_HOME.
        #[arg(long)]
        data_home: Option<PathBuf>,
    },
    /// Render the starter template previews from their SVG sources.
    RenderPreviews,
}

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask has no parent directory")?;
    match Cli::parse().task {
        Task::InstallDesktop { data_home } => install_desktop(root, data_home),
        Task::RenderPreviews => render_previews(root),
    }
}

fn default_data_home() -> Result<PathBuf> {
    if let Some(dir) = env::var_os("XDG_DATA_HOME").filter(|dir| !dir.is_empty()) {
        return Ok(dir.into());
    }
    let home = env::var_os("HOME").ok_or("HOME is not set")?;
    Ok(Path::new(&home).join(".local/share"))
}

fn find_program(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

fn run(program: &Path, args: &[&str]) -> Result<()> {
    let status = Command::new(program).args(args).status()?;
    if !status.success() {
        return Err(format!("{} failed: {status}", program.display()).into());
    }
    Ok(())
}

fn desktop_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

/// Desktop Exec has its own quoting rules; it is not a shell command.
fn exec_quote(value: &str) -> String {
    let mut quoted = value.replace('%', "%%");
    for character in ['\\', '"', '`', '$'] {
        quoted = quoted.replace(character, &format!("\\{character}"));
    }
    desktop_escape(&format!("\"{quoted}\""))
}

fn install_desktop(root: &Path, data_home: Option<PathBuf>) -> Result<()> {
    let default_home = default_data_home()?;
    let data_home = data_home.unwrap_or_else(|| default_home.clone());
    let cargo =
        find_program("cargo").ok_or("cargo must be available to install development launchers")?;
    let applications = data_home.join("applications");
    fs::create_dir_all(&applications)?;
    let root_text = root.to_str().ok_or("non UTF-8 repository path")?;
    let manifest = root.join("Cargo.toml");
    for (app_id, name, comment) in [
        (
            "lasercraft",
            "Lasercraft",
            "Design and prepare laser craft projects",
        ),
        (
            "lasercraft-simulator",
            "Lasercraft Simulator",
            "Operate the virtual laser machine",
        ),
    ] {
        // hicolor does not declare a 1024x1024/apps directory. KDE ignores
        // icons installed only there, even when the desktop/app IDs match.
        let source =
            ImageReader::open(root.join(format!("assets/icons/{app_id}.png")))?.decode()?;
        for size in [16, 22, 24, 32, 48, 64, 128, 256, 512] {
            let icons = data_home.join(format!("icons/hicolor/{size}x{size}/apps"));
            fs::create_dir_all(&icons)?;
            source
                .resize_exact(size, size, FilterType::Lanczos3)
                .save(icons.join(format!("{app_id}.png")))?;
        }
        let command = [
            cargo.to_str().ok_or("non UTF-8 cargo path")?,
            "run",
            "--locked",
            "--manifest-path",
            manifest.to_str().ok_or("non UTF-8 repository path")?,
            "-p",
            app_id,
            "--bin",
            app_id,
        ]
        .map(exec_quote)
        .join(" ");
        let destination = applications.join(format!("{app_id}.desktop"));
        fs::write(
            &destination,
            format!(
                "[Desktop Entry]\nType=Application\nName={name}\nComment={comment}\n\
                 Exec={command}\nPath={}\nIcon={app_id}\nStartupWMClass={app_id}\n\
                 Terminal=false\nCategories=Graphics;Engineering;\n",
                desktop_escape(root_text)
            ),
        )?;
        println!("{}", destination.display());
    }
    if let Some(updater) = find_program("update-desktop-database") {
        run(&updater, &[applications.to_str().ok_or("non UTF-8 path")?])?;
    }
    let hicolor = data_home.join("icons/hicolor");
    if let Some(updater) = find_program("gtk-update-icon-cache") {
        let hicolor = hicolor.to_str().ok_or("non UTF-8 path")?;
        run(&updater, &["--force", "--ignore-theme-index", hicolor])?;
    }
    // Refresh the current desktop only for a normal per-user installation,
    // never when staging files in an isolated --data-home.
    // A staging run may target a fresh account where the default does not exist yet.
    let is_default = match (
        fs::canonicalize(&data_home),
        fs::canonicalize(&default_home),
    ) {
        (Ok(target), Ok(default)) => target == default,
        _ => false,
    };
    let sycoca = find_program("kbuildsycoca6").or_else(|| find_program("kbuildsycoca5"));
    if let (Some(updater), true) = (sycoca, is_default) {
        run(&updater, &["--noincremental"])?;
        // Updating sycoca does not invalidate the running shell/KWin icon
        // loaders, which also cache failed lookups. Use KDE's icon-change
        // signal (Desktop group), as KIconLoader::emitChange does.
        if let (Some(sender), Some(_)) = (
            find_program("dbus-send"),
            env::var_os("DBUS_SESSION_BUS_ADDRESS"),
        ) {
            run(
                &sender,
                &[
                    "--session",
                    "--type=signal",
                    "/KIconLoader",
                    "org.kde.KIconLoader.iconChanged",
                    "int32:0",
                ],
            )?;
        }
    }
    Ok(())
}

const PREVIEW_WIDTH: u32 = 118;
const PREVIEW_HEIGHT: u32 = 85;
/// Render at 3x the preview width, then downscale, for clean thin strokes.
const RENDER_WIDTH: u32 = 354;

fn render_previews(root: &Path) -> Result<()> {
    let templates = root.join("assets/templates");
    let mut sources: Vec<PathBuf> = fs::read_dir(&templates)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<_>>()?;
    sources.retain(|path| path.extension().is_some_and(|ext| ext == "svg"));
    sources.sort();
    for source in sources {
        let tree = resvg::usvg::Tree::from_data(&fs::read(&source)?, &Default::default())?;
        let size = tree.size();
        let scale = RENDER_WIDTH as f32 / size.width();
        let height = (size.height() * scale).round().max(1.) as u32;
        let mut pixmap =
            resvg::tiny_skia::Pixmap::new(RENDER_WIDTH, height).ok_or("empty template")?;
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );
        // tiny-skia stores premultiplied alpha; compositing onto white below
        // works on straight RGBA.
        let pixels = pixmap
            .pixels()
            .iter()
            .flat_map(|pixel| {
                let pixel = pixel.demultiply();
                [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()]
            })
            .collect();
        let rendered =
            RgbaImage::from_raw(RENDER_WIDTH, height, pixels).ok_or("bad render buffer")?;
        let fit =
            (PREVIEW_WIDTH as f32 / RENDER_WIDTH as f32).min(PREVIEW_HEIGHT as f32 / height as f32);
        let width = ((RENDER_WIDTH as f32 * fit).round() as u32).max(1);
        let fitted_height = ((height as f32 * fit).round() as u32).max(1);
        let image = imageops::resize(&rendered, width, fitted_height, FilterType::Lanczos3);
        let mut canvas = RgbaImage::from_pixel(PREVIEW_WIDTH, PREVIEW_HEIGHT, Rgba([255; 4]));
        imageops::overlay(
            &mut canvas,
            &image,
            i64::from((PREVIEW_WIDTH - width) / 2),
            i64::from((PREVIEW_HEIGHT - fitted_height) / 2),
        );
        let output = source.with_extension("png");
        image::DynamicImage::ImageRgba8(canvas)
            .into_rgb8()
            .save(&output)?;
        println!("{}", output.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_arguments_are_quoted_for_desktop_entries() {
        assert_eq!(exec_quote("/a b/cargo"), "\"/a b/cargo\"");
        assert_eq!(exec_quote("50%$x\"`\\"), r#""50%%\\$x\\"\\`\\\\""#);
        assert_eq!(desktop_escape("a\nb"), "a\\nb");
    }
}
