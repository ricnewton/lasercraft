# Lasercraft engineering guide

Lasercraft is a native editor and controller for the xTool M1 Ultra on Linux,
Windows and macOS, written in Rust with GPUI. The GUI, `lasercraft-cli` and
`lasercraft-mcp` drive the same engine. An independent simulator stands in for the device in tests.

## Build and test

Set up a machine with `./scripts/bootstrap-ubuntu.sh` (see README
"Build and run"). The toolchain is pinned in `rust-toolchain.toml`.

```sh
cargo run                                   # desktop app
cargo run -p lasercraft-simulator           # simulator with its operator UI
cargo nextest run -E 'test(/<name>/)'       # tests matching <name>, while iterating
./check.sh                                  # fmt, strict Clippy, all tests (isolated)
cargo bench --bench engine [filter]         # engine benchmarks (criterion)
scripts/isolated.sh cargo test --release --bin lasercraft ui_bench -- --ignored --nocapture --skip ui_stress
                                            # startup and canvas frame benchmarks
cargo bench --bench stress [filter]         # grow designs until each operation fails or passes 10 s
scripts/isolated.sh cargo test --release --bin lasercraft ui_stress -- --ignored --nocapture
                                            # the same for GUI frames (1 s budget)
```

- `./check.sh` must pass before a PR is ready. CI (`.github/workflows/ci.yml`)
  runs fmt and Clippy, and beside them the full isolated suite, on every PR
  and push to main. `.github/workflows/nightly.yml` runs the full suite again
  with the soaks (also on manual dispatch), `cargo deny check`
  (`deny.toml`) and the `fuzz/` targets (`fuzz/run.sh [seconds]`, needs
  nightly and cargo-fuzz) every night, and runs `benches/engine.rs` and the
  GUI benchmarks in `src/ui_bench.rs` (startup to first frame, canvas frames
  of the busy design in a GPUI test window: layout and paint, no GPU),
  failing when a benchmark is over 30% slower than earlier nights; coverage
  is `coverage.yml`, weekly and on manual dispatch. `.github/workflows/platforms.yml` runs Clippy
  and the unit and in-process `it` suites on Windows and macOS for every PR.
  OS differences live in `src/platform.rs`; tests that need FIFOs, `/proc` or
  Unix permissions are `#[cfg(unix)]` or `#[cfg(target_os = "linux")]`.
- `scripts/isolated.sh <command>` runs anything with a private HOME, XDG
  directories and a loopback-only network. Use it for tests that bind the
  discovery port or launch adapters.
- Integration tests build into one `it` binary per crate: add a new file to
  `tests/it.rs`. Only tests that open real sockets or start the simulator
  process get their own `[[test]]` target in `Cargo.toml`.
- `./check.sh` needs cargo-nextest (`scripts/bootstrap-ubuntu.sh` installs it)
  and runs every test in its own process and private network
  (`scripts/netns-runner.sh`), fully parallel. Cargo uses every core. On a
  32-core machine it takes about 4 minutes from clean and under a minute
  after a one-line engine change. While iterating, run only the tests you
  touch with a nextest filter, then `./check.sh` once before the PR. A faster
  linker (mold, wild), less debug info and sccache measured no gain, so the
  build uses none of them.
- `#[ignore]` tests are long corpus and stress gates. Run them explicitly with
  `cargo test -p <package> --test it <name> -- --ignored`.
- GUI changes come with an in-process UI test in `src/ui_tests.rs`. Each test
  opens the real `Studio` in a GPUI test window (`#[gpui::test]`,
  `VisualTestContext`), clicks elements found by `.debug_selector(..)`, types
  with `simulate_keystrokes`/`simulate_input`, resizes with `simulate_resize`,
  and lets the poll loop run with `settle`. Device work uses the in-memory
  simulator (`lasercraft_verification::engine_harness::Harness`); no display
  or port is needed.
- Run native GUI journeys headless (Xvfb, see `verification/NATIVE-RUNNER.md`),
  never on the owner's display.
- Keep build output in `target/`; never build in `/tmp`.

## Build budgets

CI checks these with `scripts/budget.sh` and lists them in the job summary.
Time budgets warn, because shared runners are noisy; size budgets fail.

| Budget | Limit | Checked in |
| --- | --- | --- |
| PR check job (fmt, Clippy) | 6 min | `ci.yml` |
| PR test job (cached build and full suite) | 15 min | `ci.yml` |
| Test build with cached dependencies | 15 min | `nightly.yml` |
| Full test suite (nextest) | 20 min | `nightly.yml` |
| Test rebuild after touching `src/lib.rs` | 5 min | `nightly.yml` |
| `lasercraft-cli` and `lasercraft-mcp` release binaries (stripped) | 24 MB each | `nightly.yml` |

A PR that adds a dependency states its build-time and binary-size cost in the
description. Lower a limit when the measured value stays well under it.

## Layout and layering

| Path | Role |
| --- | --- |
| `crates/model` | `lasercraft-model`: document model, geometry, text, SVG import, project files |
| `crates/plan` | `lasercraft-plan`: processing, vector planning, frame planning and planar job preparation |
| `crates/ui-model` | `lasercraft-ui-model`: GPUI-free view models: the panel registry, the docking layout, and panel view models (Objects, layers, text drawers, History, process settings draft, materials, framing, Preview simulator). New panel state goes here, not in `Studio` |
| `crates/xtool` | `lasercraft-xtool`: xTool M1 Ultra protocol, codecs, firmware and TLS/WebSocket transport |
| `src/lib.rs` and modules | Engine: session services, device service and controllers; re-exports the model, plan and xtool modules |
| `src/main.rs` and `*_ui.rs` | GPUI desktop app |
| `src/bin/` | CLI and MCP adapters |
| `simulator/` | Independent device simulator |
| `verification/` | Test harnesses, native journeys and fixture tooling |
| `tests/` | Integration tests for the root crate |
| `docs/` | Architecture, design, protocol, ADRs and plans; index in `docs/README.md` (test fixtures live in `tests/fixtures/`) |

- Dependencies point one way: UI and adapters depend on the engine, never the
  reverse. Inside the engine, `lasercraft-plan` depends on `lasercraft-model`,
  `lasercraft-xtool` on both, and `lasercraft` on all three; a lower crate never
  names a higher one. The engine library, CLI and MCP build without GPUI
  (`./check.sh` checks `--no-default-features`). The engine drives the device through the `Machine` trait
  (`src/machine.rs`); `DeviceService` is the xTool implementation. GUI, CLI and
  MCP go through the same typed `SessionHandle` controllers and keep their
  document, revision, selection and connection guards. Never bypass a guard to
  make a test pass.
- The simulator decodes the protocol independently. Do not share production
  codecs or reducers with it.
- Keep code well factored. Less code is better than more code for the same
  features: prefer deleting and simplifying over adding, reuse what exists
  before writing something new, and remove dead paths instead of leaving them.
- Prefer established crates over custom infrastructure. Follow
  `docs/architecture/coding-standards.md` and `docs/architecture/error-handling.md`.
- No backwards compatibility: change internal APIs and file formats freely and
  delete the old path rather than migrating it.

## Safety

- Default to the simulator. Every physical laser operation is attended: the
  owner presses Start on the machine. Never resume device work from an earlier
  approval.
- Never weaken device admission rules, bed bounds checks or interlock handling.
  Distinguish refused, pending, unknown and completed outcomes, and never retry a
  command whose reply was lost.

## Definition of done

- The change is covered by automated tests: unit or integration tests for the
  engine, an in-process UI test for GUI behaviour, and a simulator journey for a
  new or changed workflow.
- Simplify pass: review the diff for less code. Remove duplication, dead code
  and needless abstraction, and reuse existing helpers. A change that deletes
  more than it adds is welcome.
- `./check.sh` passes locally and CI is green.
- User-visible text is plain language. Protocol details go in optional details.
- The linked issue is closed by the PR. Work status lives in GitHub Issues and
  the project board, not in docs.

## Commits and PRs

- Plain imperative commit messages (`Fix framing for text objects`), no
  `feat:`/`fix:` prefixes. Squash work into a few coherent commits.
- One topic per PR; reference its issue with `Closes #N`.
- Rust only for tooling and test orchestration; no Python wrappers.
- Never commit run evidence. Tests, journeys and tools write it (screenshots,
  traces, receipts) under `target/`; CI keeps it as 30-day workflow artefacts.
  Historical evidence lives in the private `ricnewton/lasercraft-evidence`
  repository, indexed by `docs/evidence-index.md`; files tests still read are
  copied under `tests/fixtures/evidence/`.
