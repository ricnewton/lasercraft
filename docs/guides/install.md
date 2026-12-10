# Installing a release build

Each version tag builds a release with one download per platform. The
builds are not signed, so Windows and macOS warn the first time you open them.

| Platform | Download | What's inside |
| --- | --- | --- |
| Linux x86-64 | `lasercraft-<version>-x86_64-unknown-linux-gnu.tar.gz` | `lasercraft`, `lasercraft-cli`, `lasercraft-mcp`, `lasercraft-simulator`, icon |
| Windows x86-64 | `lasercraft-<version>-x86_64-pc-windows-msvc.zip` | the same four programs as `.exe` |
| macOS Apple silicon | `lasercraft-<version>-aarch64-apple-darwin.dmg` | `Lasercraft.app` and a "Command line tools" folder |

## Linux

Unpack the tarball anywhere and run `./lasercraft`. It needs the same system
libraries as a source build (`scripts/bootstrap-ubuntu.sh` lists them).

## Windows

1. Unzip the folder and open `lasercraft.exe`.
2. SmartScreen says "Windows protected your PC". Choose **More info**, then
   **Run anyway**. This only happens once per download.
3. Lasercraft only makes outgoing connections, so Windows Defender Firewall
   does not ask about it, and searching for a laser works straight away. The
   simulator does accept connections: the first time it starts, Windows asks
   whether to allow it on public and private networks. Choose **Allow** to
   reach it from another computer; on the same PC it works either way.

## macOS

1. Open the `.dmg` and drag **Lasercraft** to **Applications**.
2. The first time, right-click Lasercraft and choose **Open**, then **Open**
   again. (A double-click says the developer can't be verified.) On macOS 15 and
   later, if there is no Open button, go to System Settings > Privacy &
   Security and choose **Open Anyway**.
3. The first search for a laser asks for **Local Network** access. Allow it,
   or Lasercraft can't find or reach the laser. You can change this later in
   System Settings > Privacy & Security > Local Network.
4. The command line tools are in the "Command line tools" folder. Copy them
   onto your `PATH`; macOS may ask you to allow each one the first time, as in
   step 2.

## Making a release

See [releasing.md](releasing.md). A tag such as `v0.1.1` builds all three
packages, publishes the crates to crates.io and creates the GitHub Release with
the packages attached. Run the workflow by hand (Actions > release > Run workflow) to build
the packages without making a release.
