# Lasercraft

[![ci](https://github.com/ricnewton/lasercraft/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ricnewton/lasercraft/actions/workflows/ci.yml)

Lasercraft is a native desktop app for designing and running jobs on xTool
laser cutters. It runs on Linux, Windows and macOS, is written in Rust, and
targets the xTool M1 Ultra.

You can draw or import artwork, choose how each part is scored, engraved or cut,
preview the laser path and send the job to the laser. Anything you can do in the
window you can also do from a command-line tool or an MCP server, so a script or
an AI assistant can work on the same project you see on screen.

![The Lasercraft editor with the demo coaster box open](docs/images/editor.png)

> **Status:** early and unfinished. Design, save and process all work against the
> built-in simulator. Real-laser support is being qualified one feature at a time,
> and every physical job waits for someone at the machine to press its Start
> button.

## Supported machines and platforms

| | Status |
| --- | --- |
| xTool M1 Ultra | Supported and tested on a real machine |
| Other xTool lasers | Not supported yet |
| Linux (Ubuntu 24.04 or 26.04, Debian 13; X11 or Wayland) | Supported |
| Windows 10 (1803 or later) and 11 | Builds and passes the test suite in CI; not yet checked against a real laser |
| macOS 12 or later on Apple silicon | Builds and passes the test suite in CI; not yet checked against a real laser |

## Features

- **Design.** Draw shapes, text in any installed font and single-line text for
  scoring. Import SVG, DXF, PDF and bitmaps, trace a bitmap into paths, and add
  QR codes and barcodes. Group, align, distribute, array, nest and arrange
  objects, and split a project across several sheets.
- **Templates and generators.** Start from editable boxes, coasters, gift tags
  and place mats, or generate a box or a jigsaw puzzle to size.
- **Set up the job.** Mark each object as Score, Engrave, Cut, Foil (the hot
  foil pen) or Info (notes that never reach the laser), set power, speed and
  passes per layer, pick a material, and burn a material test grid to find
  settings.
- **Preview.** See the laser path, travel moves and an estimated time before
  anything runs, and frame the job on the bed.
- **Process.** Connect over the network, check the job, then send it. The laser
  starts only when you press its physical button.
- **Your workspace.** Menus, a command palette, shortcuts you can rebind, and
  panels and toolbars you can dock, tab or float.
- **Simulator.** A separate simulator behaves like an M1 Ultra on the network,
  so you can try everything without a laser.
- **Automation.** `lasercraft-cli` and `lasercraft-mcp` attach to the running
  app and use the same controls as the UI.

![Checking a job before processing](docs/images/check-before-processing.png)

## Install with cargo

You need a recent Rust (1.100 or later, from [rustup](https://rustup.rs)). On
Linux you also need the development packages GPUI links against. On Debian or
Ubuntu:

```sh
sudo apt install build-essential libxkbcommon-dev libxkbcommon-x11-dev \
    libxcb1-dev libfontconfig-dev libfreetype-dev libwayland-dev libvulkan1
cargo install lasercraft --locked
```

This installs `lasercraft`, `lasercraft-cli` and `lasercraft-mcp`.
`cargo install lasercraft-simulator --locked` adds the simulator, for trying
Lasercraft without a laser.

## Build and run

You need [rustup](https://rustup.rs). The toolchain version is pinned in
`rust-toolchain.toml` and rustup installs it on first build. On Linux the
bootstrap script installs the system packages GPUI needs (Vulkan, X11, Wayland
and fontconfig libraries):

```sh
git clone https://github.com/ricnewton/lasercraft
cd lasercraft
./scripts/bootstrap-ubuntu.sh
cargo run --release
```

`cargo run --release -- --demo` opens a sample coaster box to explore. There are
more projects to open, including boxes, ornaments, a sign and a jigsaw, in
[examples/](examples/README.md).
`cargo run --release --features camera` adds "From camera" to the bed photo
panel, for a webcam above the bed (Linux).
`cargo xtask install-desktop` adds Lasercraft and the simulator to your
application menu.

On Windows, install the Visual Studio C++ build tools; on macOS, the Xcode
command line tools (`xcode-select --install`). Then `cargo run --release` as
above. On macOS the first search for a laser asks for local network
permission; on Windows only the simulator, which accepts connections, gets a
firewall prompt. Release downloads, and the first-launch warnings
on unsigned Windows and macOS builds, are covered in
[docs/guides/install.md](docs/guides/install.md).

### Try it without a laser

Start the simulator in a second terminal. It shows up under **Select device**:

```sh
cargo run --release -p lasercraft-simulator
```

Send a job, then press **Start** on the simulator's front panel and watch the
head trace the design. See the
[simulator guide](docs/protocol/simulator/operator-ui.md) for its controls.

![The simulator part way through the demo job](docs/images/simulator.png)

## Drive it from a script or an AI assistant

The running app publishes a private local socket. Point the CLI or MCP server
at it to read and edit the open project:

```sh
cargo run --bin lasercraft-cli -- session list
cargo run --bin lasercraft-cli -- --socket PATH object selection
cargo run --bin lasercraft-mcp -- --socket PATH   # MCP over stdio
```

Every edit carries the document revision it expects, so a script never
overwrites changes it hasn't seen. Neither tool can start the laser. See
[CLI usage](docs/architecture/cli.md),
[automation and MCP](docs/architecture/automation.md) and the
[design assistant guide](docs/guides/design-assistant.md).

## Develop

```sh
cargo test -p lasercraft --test it <name>   # one integration test
./check.sh                                  # fmt, strict Clippy, every test
```

`./check.sh` needs `cargo-nextest` and `iproute2`. It runs each test in its own
network namespace with a throwaway home directory, so tests never touch your
files or a running simulator. Without a GPU, set
`VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json` to render with Mesa's
software driver. A full test build needs about 20 GB of disk.

[AGENTS.md](AGENTS.md) covers the code layout, testing and coding rules, and the
[documentation index](docs/README.md) covers architecture, the device protocol
and plans.

## Contributing

Bug reports and pull requests are welcome in
[GitHub Issues](https://github.com/ricnewton/lasercraft/issues). This is a
personal project, so there's no promise of support or of a reply.

## Safety

Lasers start fires and damage eyes. Development and tests run offline against
the simulator, which says nothing about physical safety. Anything that moves the
head, fires the laser or changes firmware is a separate, attended operation.
Stay with the machine while it runs.

## Licence

Lasercraft is licensed under either the [Apache License, Version 2.0](LICENSE-APACHE)
or the [MIT licence](LICENSE-MIT), at your option. Unless you say otherwise, any
contribution you submit is dual-licensed the same way.

Bundled fonts keep their own licences: the SIL Open Font License 1.1 and the
Hershey Fonts licence. Each licence file sits next to its font in
[crates/model/assets/fonts](crates/model/assets/fonts/README.md).

Lasercraft works with xTool lasers but is not made, endorsed or supported by
xTool. xTool is a trademark of its owner.
