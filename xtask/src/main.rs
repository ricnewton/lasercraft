//! Repository maintenance tasks. Run with `cargo xtask <task>`.

use clap::{Parser, Subcommand};
use image::ImageReader;
use image::imageops::FilterType;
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
    /// Package release binaries for one target into target/dist: a tarball on
    /// Linux, a zip on Windows and a .dmg holding Lasercraft.app on macOS.
    PackageRelease {
        /// Rust target triple the binaries were built for.
        target: String,
        /// Version or tag, such as v0.2.0.
        version: String,
    },
}

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask has no parent directory")?;
    match Cli::parse().task {
        Task::InstallDesktop { data_home } => install_desktop(root, data_home),
        Task::PackageRelease { target, version } => package_release(root, &target, &version),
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
        // Pre-rendered sizes (assets/icons/hicolor) win over downscaling: the
        // app's small sizes use a simpler drawing that stays legible.
        let source =
            ImageReader::open(root.join(format!("assets/icons/{app_id}.png")))?.decode()?;
        for size in [16, 22, 24, 32, 48, 64, 128, 256, 512] {
            let icons = data_home.join(format!("icons/hicolor/{size}x{size}/apps"));
            fs::create_dir_all(&icons)?;
            let destination = icons.join(format!("{app_id}.png"));
            let rendered = root.join(format!("assets/icons/hicolor/{size}x{size}/{app_id}.png"));
            if rendered.exists() {
                fs::copy(&rendered, &destination)?;
            } else {
                source
                    .resize_exact(size, size, FilterType::Lanczos3)
                    .save(&destination)?;
            }
        }
        let scalable = root.join(format!("assets/icons/{app_id}.svg"));
        if scalable.exists() {
            let icons = data_home.join("icons/hicolor/scalable/apps");
            fs::create_dir_all(&icons)?;
            fs::copy(&scalable, icons.join(format!("{app_id}.svg")))?;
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

const RELEASE_TOOLS: [&str; 3] = ["lasercraft-cli", "lasercraft-mcp", "lasercraft-simulator"];

/// Packages the release binaries with the platform's own archive tools and
/// writes the archive's path to $GITHUB_OUTPUT as `file=` when set.
fn package_release(root: &Path, target: &str, version: &str) -> Result<()> {
    let version = version.strip_prefix('v').unwrap_or(version);
    let bin = root.join("target").join(target).join("release");
    let name = format!("lasercraft-{version}-{target}");
    let dist = root.join("target/dist");
    let stage = dist.join(&name);
    if dist.exists() {
        fs::remove_dir_all(&dist)?;
    }
    fs::create_dir_all(&stage)?;
    for doc in ["README.md", "LICENSE-MIT", "LICENSE-APACHE"] {
        fs::copy(root.join(doc), stage.join(doc))?;
    }
    let icon = root.join("assets/icons/lasercraft.png");
    let file = if target.contains("linux") {
        for exe in std::iter::once("lasercraft").chain(RELEASE_TOOLS) {
            fs::copy(bin.join(exe), stage.join(exe))?;
        }
        fs::copy(&icon, stage.join("lasercraft.png"))?;
        let file = dist.join(format!("{name}.tar.gz"));
        run_in(&dist, "tar", &["-czf", &format!("{name}.tar.gz"), &name])?;
        file
    } else if target.contains("windows") {
        for exe in std::iter::once("lasercraft").chain(RELEASE_TOOLS) {
            let exe = format!("{exe}.exe");
            fs::copy(bin.join(&exe), stage.join(&exe))?;
        }
        // Windows 10's bsdtar writes a zip when the name ends in .zip.
        run_in(&dist, "tar", &["-a", "-cf", &format!("{name}.zip"), &name])?;
        dist.join(format!("{name}.zip"))
    } else if target.contains("apple") {
        let icns = root.join("assets/icons/lasercraft.icns");
        package_mac_app(&bin, &stage, &icns, version)?;
        let file = dist.join(format!("{name}.dmg"));
        let volume = format!("Lasercraft {version}");
        run_in(
            &dist,
            "hdiutil",
            &[
                "create",
                "-volname",
                &volume,
                "-srcfolder",
                &name,
                "-ov",
                "-format",
                "UDZO",
                &format!("{name}.dmg"),
            ],
        )?;
        file
    } else {
        return Err(format!("unsupported target {target}").into());
    };
    println!("Packaged {}", file.display());
    if let Some(output) = env::var_os("GITHUB_OUTPUT") {
        use std::io::Write;
        let mut output = fs::OpenOptions::new().append(true).open(output)?;
        writeln!(output, "file={}", file.display())?;
    }
    Ok(())
}

fn run_in(dir: &Path, program: &str, args: &[&str]) -> Result<()> {
    let status = Command::new(program).args(args).current_dir(dir).status()?;
    if !status.success() {
        return Err(format!("{program} failed: {status}").into());
    }
    Ok(())
}

/// Lasercraft.app (Info.plist with the Local Network prompt, icon, ad-hoc
/// signature) plus a "Command line tools" folder and an Applications link.
fn package_mac_app(bin: &Path, stage: &Path, icns: &Path, version: &str) -> Result<()> {
    let app = stage.join("Lasercraft.app");
    let contents = app.join("Contents");
    fs::create_dir_all(contents.join("MacOS"))?;
    fs::create_dir_all(contents.join("Resources"))?;
    fs::copy(bin.join("lasercraft"), contents.join("MacOS/lasercraft"))?;
    let tools = stage.join("Command line tools");
    fs::create_dir_all(&tools)?;
    for exe in RELEASE_TOOLS {
        fs::copy(bin.join(exe), tools.join(exe))?;
    }
    // Pre-built from assets/icons/lasercraft-macos.svg (Apple icon grid
    // padding and shadow), so packaging needs no iconutil.
    fs::copy(icns, contents.join("Resources/lasercraft.icns"))?;
    fs::write(contents.join("Info.plist"), info_plist(version))?;
    // Unsigned builds still need a consistent ad-hoc signature on Apple silicon.
    run(
        Path::new("codesign"),
        &["--force", "--deep", "--sign", "-", path_str(&app)?],
    )?;
    #[cfg(unix)]
    std::os::unix::fs::symlink("/Applications", stage.join("Applications"))?;
    Ok(())
}

fn path_str(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| format!("{} is not UTF-8", path.display()).into())
}

fn info_plist(version: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Lasercraft</string>
    <key>CFBundleDisplayName</key><string>Lasercraft</string>
    <key>CFBundleIdentifier</key><string>io.github.ricnewton.lasercraft</string>
    <key>CFBundleExecutable</key><string>lasercraft</string>
    <key>CFBundleIconFile</key><string>lasercraft</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>{version}</string>
    <key>CFBundleVersion</key><string>{version}</string>
    <key>LSMinimumSystemVersion</key><string>12.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSLocalNetworkUsageDescription</key>
    <string>Lasercraft finds and talks to your laser on the local network.</string>
</dict>
</plist>
"#
    )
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
