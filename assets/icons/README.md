# Application icons

## Lasercraft

A red laser beam fires into a glowing cell of a honeycomb bed, on a dark
rounded tile. The design is original artwork made for this project in
December 2026.

| File | Use |
| --- | --- |
| `lasercraft.svg` | Master drawing (512 × 512 viewBox); Linux `scalable` icon |
| `lasercraft-small.svg` | 32 px and below: bigger cells, thicker lines and beam |
| `lasercraft-macos.svg` | macOS: Apple icon-grid padding and a drop shadow |
| `lasercraft.png` | 1024 px render of the master; Linux release archive |
| `hicolor/<n>x<n>/lasercraft.png` | Pre-rendered theme sizes (16–32 from the small drawing) |
| `lasercraft.ico` | Windows: 16, 20, 24, 32, 40, 48, 64 and 256 px |
| `lasercraft.rc` | Embeds the .ico as resource 1 in `lasercraft.exe` (`build.rs`) |
| `lasercraft.icns` | macOS bundle icon, 16–1024 px from the macOS drawing |

Rendering the SVGs needs a browser engine (they use blur filters and masks);
the PNG, ICO and ICNS files are rendered with Chromium at each exact size
rather than downscaled.

## Lasercraft Simulator

`lasercraft-simulator.png`: amber virtual-machine cube and ivory play symbol,
1024 × 1024 RGBA, generated on 18 October 2026. The installer downscales it.

## Installing on Linux

Run `cargo xtask install-desktop` from the repository root. No application
rebuild is needed for the desktop icon association. The installer copies the
pre-rendered hicolor sizes and the scalable SVG, and downscales any size that
has no pre-rendered file.
