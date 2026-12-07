#!/usr/bin/env bash
# Packages the release binaries for one target into target/dist/:
# a tarball on Linux, a zip on Windows and a .dmg holding Lasercraft.app on
# macOS. Used by .github/workflows/release.yml.
#
#   scripts/package-release.sh <rust-target> <version-or-tag>
#
# Writes the archive's path to $GITHUB_OUTPUT as `file=` when set.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

target=$1
version=${2#v}
bin=target/$target/release
name=lasercraft-$version-$target
dist=target/dist
stage=$dist/$name
tools=(lasercraft-cli lasercraft-mcp lasercraft-simulator)

rm -rf "$dist"
mkdir -p "$stage"
cp README.md LICENSE-MIT LICENSE-APACHE "$stage/"

case $target in
*linux*)
    for exe in lasercraft "${tools[@]}"; do cp "$bin/$exe" "$stage/"; done
    cp assets/icons/lasercraft.png "$stage/"
    file=$dist/$name.tar.gz
    tar -C "$dist" -czf "$file" "$name"
    ;;
*windows*)
    for exe in lasercraft "${tools[@]}"; do cp "$bin/$exe.exe" "$stage/"; done
    file=$dist/$name.zip
    (cd "$dist" && 7z a -tzip "$name.zip" "$name" >/dev/null)
    ;;
*apple*)
    app=$stage/Lasercraft.app/Contents
    mkdir -p "$app/MacOS" "$app/Resources" "$stage/Command line tools"
    cp "$bin/lasercraft" "$app/MacOS/"
    for exe in "${tools[@]}"; do cp "$bin/$exe" "$stage/Command line tools/"; done
    iconset=$dist/lasercraft.iconset
    mkdir -p "$iconset"
    for size in 16 32 128 256 512; do
        sips -z $size $size assets/icons/lasercraft.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
        double=$((size * 2))
        sips -z $double $double assets/icons/lasercraft.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
    done
    iconutil -c icns "$iconset" -o "$app/Resources/lasercraft.icns"
    cat >"$app/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Lasercraft</string>
    <key>CFBundleDisplayName</key><string>Lasercraft</string>
    <key>CFBundleIdentifier</key><string>io.github.ricnewton.lasercraft</string>
    <key>CFBundleExecutable</key><string>lasercraft</string>
    <key>CFBundleIconFile</key><string>lasercraft</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>12.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSLocalNetworkUsageDescription</key>
    <string>Lasercraft finds and talks to your laser on the local network.</string>
</dict>
</plist>
PLIST
    # Unsigned builds still need a consistent ad-hoc signature on Apple silicon.
    codesign --force --deep --sign - "$stage/Lasercraft.app"
    ln -s /Applications "$stage/Applications"
    file=$dist/$name.dmg
    hdiutil create -volname "Lasercraft $version" -srcfolder "$stage" -ov -format UDZO "$file" >/dev/null
    ;;
*)
    echo "unsupported target $target" >&2
    exit 1
    ;;
esac

echo "Packaged $file"
if [ -n "${GITHUB_OUTPUT:-}" ]; then
    echo "file=$file" >>"$GITHUB_OUTPUT"
fi
