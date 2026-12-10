# Releasing a version

A release goes to two places: crates.io, so `cargo install lasercraft` works,
and a GitHub release with prebuilt downloads (`.github/workflows/release.yml`
builds those when a `v*` tag is pushed).

## What is published to crates.io

| Crate | From | Notes |
| --- | --- | --- |
| `lasercraft-gpui-linux` | `ricnewton/gpui-pre-linux` | Our fork of `gpui-pre-linux` (library name `gpui_linux`). Publish it first, and only when the fork changes. |
| `lasercraft-model`, `lasercraft-plan`, `lasercraft-xtool`, `lasercraft-ui-model` | `crates/` | Libraries the app depends on. |
| `lasercraft` | repository root | The app, `lasercraft-cli` and `lasercraft-mcp`. |
| `lasercraft-simulator` | `simulator/` | The simulator. Its TLS identity lives in `simulator/certs/` so the package carries it. |

The verification harness and xtask are `publish = false`.

The workspace takes the fork from its pinned git revision; `cargo publish`
drops the git source and keeps the version, so the published fork version and
the `version` in `[workspace.dependencies]` must match.

## Steps

Versions stay on 0.1.x until Lasercraft is much closer to 1.0. Every
published workspace crate shares one version.

1. On a branch, change `0.1.0` to the new version (say `0.1.1`) in the root
   `Cargo.toml`: once under `[workspace.package]` and once in each of the four
   `lasercraft-*` lines under `[workspace.dependencies]`. Run `cargo check`
   so `Cargo.lock` follows, and merge the PR.
2. Tag the merged commit and push the tag:

   ```sh
   git tag v0.1.1 && git push origin v0.1.1
   ```

3. `.github/workflows/release.yml` then builds the Linux, Windows and macOS
   downloads, checks that the tag matches the workspace version, runs
   `cargo publish --workspace --locked`, and creates the GitHub release with
   the downloads attached and generated notes.

Publishing uses the repository secret `CARGO_REGISTRY_TOKEN`: a crates.io API
token with the `publish-update` scope (and `publish-new` while new crates
are being added), set under Settings, Secrets and variables, Actions.

If the GPUI fork changes, bump its version in `ricnewton/gpui-pre-linux`,
publish it from there by hand with `cargo publish`, and update the
`lasercraft-gpui-linux` line in `[workspace.dependencies]`.

To check a release by hand: `cargo install lasercraft --locked` on a clean
machine.
