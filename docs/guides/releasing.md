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

1. Bump `version` in the root and `crates/*` manifests (and the `=x.y.z`
   requirements on the path dependencies), and merge that.
2. Once per machine, log in: `cargo login` and paste a crates.io API token
   with the `publish-new` and `publish-update` scopes.
3. If the fork changed, publish it from a checkout of `ricnewton/gpui-pre-linux`
   main: `cargo publish`.
4. From an up-to-date `main` of this repository:

   ```sh
   cargo publish --workspace --locked
   ```

   Cargo publishes the crates in dependency order and waits for each to
   appear in the index. crates.io lets a new account create only a few new
   crates in a burst; if it answers 429 Too Many Requests, wait the time it
   gives and run the command again (already-published crates are skipped with
   `--exclude`).
5. Tag and push: `git tag v0.1.0 && git push origin v0.1.0`. The release
   workflow builds the downloads into a draft release; publish the draft on
   GitHub.
6. Check: `cargo install lasercraft --locked` on a clean machine.
