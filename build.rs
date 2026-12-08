//! Embeds the app icon in the Windows `lasercraft` executable. Explorer and
//! the taskbar show icon resource 1, and GPUI's window class loads it too.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    windows_icon();
}

#[cfg(windows)]
fn windows_icon() {
    let icons = std::path::Path::new("assets/icons");
    println!("cargo:rerun-if-changed=assets/icons/lasercraft.rc");
    println!("cargo:rerun-if-changed=assets/icons/lasercraft.ico");
    let windows_target = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    if !windows_target || std::env::var_os("CARGO_FEATURE_DESKTOP").is_none() {
        return;
    }
    embed_resource::compile_for(
        icons.join("lasercraft.rc"),
        ["lasercraft"],
        embed_resource::ParamsIncludeDirs([icons]),
    )
    .manifest_optional()
    .expect("embedding the Windows app icon");
}
