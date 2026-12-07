# UI framework review and layering (December 2026)

Date: 5 December 2026. Research and recommendation only; no UI migration is
started by this document.

Rich asked two things: is GPUI still the right UI library, compared with the
credible alternatives as of late 2026, and how well does the code meet two
design principles:

1. **Thin UI over a testable engine.** Business logic lives in a cleanly
   separated engine that is easy to test; the UI is a thin layer on top.
2. **Everything drivable by CLI and/or MCP**, so an AI can run a whole
   Lasercraft session.

## Summary

**Keep GPUI, but treat it as replaceable.** The library choice matters much
less than the layering. Today about 50,000 lines of GUI code hold a lot of
workflow state that should be in the engine. That costs us more than any
framework difference, and it would have to be fixed before any switch anyway.

- GPUI is still the best fit for a Studio-style editor in Rust. Rich ranked it
  first in the October prototypes (GPUI, Iced, egui; see
  [ADR 0001](../adr/0001-gpui-gui-framework.md)). Nothing since then has
  overtaken it for this app, and its packaging story is improving: Zed is
  moving GPUI to its own repository with a crates.io release promised "in the
  coming weeks".
- The risks are real but bounded: no stable API, weekly snapshots, thin docs,
  no accessibility, and four Linux patches we carry. We manage them with a
  pinned fork and by keeping GPUI inside one crate.
- **Runner-up: egui.** It is the most active and widely used Rust GUI, has the
  best AI-facing test harness (`egui_kittest` queries widgets through the
  AccessKit tree), and the cheapest canvas. It lost the October look-and-feel
  test for a Studio-style layout. It is the fallback if GPUI stalls.
- The engine and adapter side is in better shape than the GUI side. One typed
  `Command` enum (223 commands, #44/PR #181) now drives CLI, MCP and part of the
  GUI, and attached clients can drive a running GUI session. The gaps are GUI-only
  state (drafts, tools, view, dialogs), a GUI that still mutates state outside
  `Command`, and no way for an AI to see what the user sees.

The recommended work (section 5) folds into the existing Phase 3 tickets and
adds four new ones. None of it is a migration.

## 1. What we use today

| | |
| --- | --- |
| Crates | `gpui-pre` 0.3.8 and `gpui-kit` 0.7.1 (`base` only, not the component catalogue), plus a patched `gpui-pre-linux` 0.3.8 in `vendor/` |
| Upstream now | `gpui-pre` 0.3.15 and `gpui-kit` 0.12.0 (30 Nov 2026); both publish weekly, so we are 7 snapshots behind |
| Our Linux patches | X11 XInput2 FP16.16 pointer decoding, test gating, verified clipboard transport, background worker ceiling (issue #42; fork `ricnewton/gpui-pre-linux` pending) |
| GUI code | `src/main.rs` (about 21k lines of code plus 12k of tests) and 37 `*_ui.rs` modules (about 31k lines), plus the simulator UI (2.4k) |
| GPUI features used | `canvas` (86 uses), `PathBuilder`/`paint_path` for the design canvas, keyboard/mouse handlers, `KeyBinding`, `TestAppContext`/`VisualTestContext` in-process tests (`src/ui_tests.rs`) |
| Dependency weight | Core library and CLI/MCP without GPUI: 154 crates; with GPUI: 677 |

The core library and CLI/MCP already build without GPUI (`--no-default-features`),
which is the most important property for the first principle.

## 2. Candidates as of December 2026

Versions and dates are from crates.io on 5 December 2026 unless noted.

| Library | Latest | Model | Status in late 2026 |
| --- | --- | --- | --- |
| **GPUI** (Zed) | `gpui` 0.2.2 (Oct 2025, stale); `gpui-pre` 0.3.15 weekly snapshots; Zed's new `zed-industries/gpui` repo announced Nov 2026, source not yet published | Retained + immediate hybrid, GPU, Tailwind-style styling | Powers Zed 1.0 (Apr 2026). Pre-1.0 with no semver promises. Community packaging (`gpui-pre`, `gpui-unofficial`, longbridge's `gpui-fast` with a faster layout engine) fills the gap until the official release |
| **GPUI Kit / Component** (longbridge) | 0.12.0, weekly | Component library on GPUI | 60+ components (inputs, tables, docks, menus). Pins exact `gpui-pre`; now also pulls `gpui-fast` |
| **egui / eframe** | 0.38.0 (1 Dec 2026), roughly every 2 months | Immediate mode | Most used Rust GUI (~12M recent downloads). New text stack (skrifa + vello_cpu, hinting) since 0.34. AccessKit built in. `egui_kittest` for headless, accessibility-tree-driven tests and image snapshots |
| **Iced** | 0.14.0 (7 Dec 2025) | Elm (update/view), retained | No release in a year; 1.0 "TBA". 0.14 added headless and end-to-end testing, time-travel debugging, IME and reactive rendering. Used by System76 COSMIC through their own fork |
| **Slint** | 1.19.1 (Nov 2026), regular releases | Declarative `.slint` DSL + Rust | Mature, commercially backed, good tooling (LSP, live preview). 1.17 added an embeddable MCP server for AI to inspect and drive the UI. Royalty-free licence requires an About-screen attribution; or GPLv3; or paid |
| **Xilem / Masonry** (Linebender) | 0.5.0 (3 Dec 2026) | Reactive, Vello renderer | Research-grade but moving; Vello Hybrid described as beta. Too young for this app |
| **Dioxus** (desktop/native) | 0.7.10; 0.8 alpha | React-like; webview or Blitz native renderer | Web-first. Native renderer still maturing |
| **Tauri** + web UI | 2.13 (3.0 alpha) | Rust core, HTML/JS in WebKitGTK on Linux | Mature, but adds a JS/TS frontend, which conflicts with "Rust only" |
| **GTK4 (gtk-rs / Relm4)** | gtk4 0.11.5, relm4 0.11 | Native GTK | Best Linux citizen (accessibility, IME, portals). A Studio-style look and a GPU canvas would be custom work on GSK/Cairo |
| **Freya, Floem, Makepad, Vizia** | Freya 0.6 alpha; Floem 0.2 (2024); Makepad 1.0 (May 2025); Vizia 0.4 | Various | Small user bases or slow releases. Screened out |
| **Qt via CXX-Qt** | 0.10 | QML + C++ bridge | Mature Qt, but C++ build/runtime; against Rust only |

## 3. Scoring against what Lasercraft needs

Scores are 1 (poor) to 5 (strong), judged for this app, not in general.

| Criterion | GPUI | egui | Iced | Slint | GTK4 | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Vector editor canvas (paths, hit-testing, zoom/pan, 10k paths) | 4 | 4 | 4 | 2 | 3 | GPUI `canvas` + `PathBuilder` works today. egui `Painter` and Iced `Canvas` are equally capable. Slint's `Path` element is declarative; a real editor canvas means rendering to an image yourself |
| Studio-style look (dense panels, custom controls) | 5 | 3 | 3 | 4 | 3 | Rich's own October ranking: GPUI, Iced, egui |
| Linux/X11 quality | 3 | 4 | 4 | 4 | 5 | GPUI needed four patches; X11 FP16.16 bug still upstream. egui/Iced/Slint use winit, which is widely exercised on X11 |
| Maturity and API stability | 2 | 4 | 3 | 5 | 5 | GPUI has no semver policy and weekly breaking snapshots. Iced has not released in a year |
| Docs and learning material | 2 | 4 | 3 | 5 | 4 | GPUI docs are thin; Zed's source is the reference. AI agents also know egui best |
| Performance | 5 | 4 | 4 | 4 | 4 | GPUI is fully GPU and built for a 120 fps editor. egui repaints the whole UI each frame, which is fine at our scale |
| In-process UI tests | 4 | 5 | 4 | 4 | 2 | GPUI `TestAppContext`/`VisualTestContext` works for us today. `egui_kittest` adds accessibility-tree queries and image snapshots. Iced 0.14 has headless e2e tests. Slint has a testing backend and MCP server |
| AI can drive and see the UI | 2 | 4 | 3 | 5 | 3 | GPUI has no accessibility tree, so an agent can only use our own commands. Slint ships an MCP server; egui exposes AccessKit |
| Accessibility | 1 | 4 | 2 | 4 | 5 | GPUI has none upstream (forks are experimenting with AccessKit) |
| Rust only | 5 | 5 | 5 | 4 | 5 | Slint adds its own DSL |
| Cost to switch (section 4) | 5 | 2 | 2 | 1 | 1 | Higher is cheaper; GPUI is free because we are on it |

**Reading the table.** GPUI wins on the two things users see (canvas and
Studio look) and on cost to stay. It loses on stability, docs, accessibility and
AI visibility. The first two are managed by pinning; the last two do not
depend on the GUI library if the engine exposes everything (section 5). egui is
the strongest all-rounder and the right fallback. Slint is attractive for
tooling and its MCP server, but the declarative DSL is a poor match for a
custom editor canvas, and its licence needs attribution or GPL. Iced's release
cadence has stalled, which removes it as a fallback despite a good model.

## 4. What a switch would cost

The GUI is about 52,000 lines of code plus about 12,000 lines of GUI-state
tests. A move to egui or Iced today would rewrite most of it, because:

- `Studio` is one object with 237 fields; 11 modules use `use super::*` on
  `main.rs`, so nothing is separable.
- Much of it is not rendering. Fields such as `processing_draft`,
  `transform_draft`, `pending_transform`, `transform_retry`, `text_creation`,
  `pending_selection_retry`, `pending_process_admission` and the many `*_serial`
  and `*_busy` flags are workflow state and retry logic.
- The GUI polls the engine (`poll_document_and_preferences`) instead of
  rendering snapshots.

Rough effort today: two to four months of focused agent work for egui or Iced,
with real regression risk on the text tool, framing and upload flows.

After the layering work in section 5, the GUI would be view models plus
rendering. The same switch would then mean rewriting rendering and input
only, roughly a third of today's code, against unchanged view models and tests.
**That layering is worth doing whether or not we ever switch**, which is why
the recommendation is to do it and stay.

## 5. The two principles: where we are and what to do

### 5.1 Thin UI over a testable engine

**Where we are**

- Good: `crates/model` and `crates/plan` are split out (26k lines, no GPUI).
  The engine side holds about two thirds of the code and builds without GPUI. The
  simulator is independent, and `verification/src/engine_harness` runs the real
  engine over in-memory pipes with virtual time.
- Weak: the GUI is a god object holding workflow state (above), polls on a
  timer, and calls about 100 `SessionHandle` methods directly as well as typed
  commands. GUI rules (what is selectable, when a draft is valid, retry policy)
  are only testable by driving `Studio`, which is why `main.rs` carries 255
  tests of GUI state.

**What to do** (existing tickets in the engine thread, plus additions)

1. **#45 crate split** (in progress): keep GPUI out of every crate except
   `crates/app`. Add a CI check that `cargo tree -p lasercraft-engine` has no
   `gpui*` crate.
2. **#46 snapshots, #47 services** (planned): the GUI renders immutable engine
   snapshots and sends `Command`s. Delete the poll loop.
3. **New: framework-neutral view-model layer.** A small crate
   (`crates/ui-model`, no GPUI) that turns engine snapshots into per-panel view
   models (object tree rows, inspector fields, text panel state, upload panel
   steps) and owns drafts (unsaved field edits, text being typed). Plain Rust,
   tested with ordinary unit tests and `insta` snapshots. The GPUI layer only
   lays out view models and maps input events to view-model or engine calls.
   This is where most of `Studio`'s 237 fields go. It is also what makes a
   future framework switch a rendering-only job.
4. **New: "one way in" rule.** Every user action that changes the document,
   the job or the device goes through `Command`. Direct `SessionHandle` calls
   from the GUI are removed as each panel moves to snapshots. A test lists the
   GUI's call sites into the engine and fails if a non-`Command` mutation
   appears.

Build order: do it panel by panel, starting with the text tool (Phase 4
already makes text the pilot for the new boundary), then the inspector and
object tree, then process/upload/framing.

### 5.2 Everything drivable by CLI and MCP

**Where we are**

- Strong: one typed `Command` enum (223 commands) generates the MCP tool list,
  input schemas, annotations and dispatch. The CLI and MCP have the same
  actions. Both can run standalone or attach to a running GUI through its
  session socket, with document identity and revision guards so an AI cannot
  overwrite a newer edit. Device connection, framing, marking, upload
  preparation, materials, sheets and projects are all reachable.
- Deliberate limit, keep it: attached clients cannot create the local review/Arm
  tokens or press Start. A person presses Start for every physical laser run.
- Gaps:
  - **GUI-only state is invisible to AI**: current tool, zoom/pan, open
    panels and dialogs, unsaved inspector drafts, the text being typed, hover
    hints. An agent cannot tell what the user is looking at, or put the GUI in
    a state for the user.
  - **No way to see**: there is no command that renders the canvas or the
    window to an image. An agent can read the document JSON but not check that
    it looks right.
  - **No push**: MCP clients poll status commands; there are no notifications
    when a job, frame or connection changes.
  - Some workflows are long sequences of low-level commands (prepare, review,
    arm, frame) that an agent has to know in order.

**What to do**

1. **New: UI commands for attached sessions** (`ui_state`, `set_tool`,
   `set_view` with zoom/pan/fit, `open_panel`/`close_panel`, `focus_object`).
   These go through the view-model layer from 5.1, so they cost little once it
   exists, and they make GUI tests and AI driving the same thing.
2. **New: render commands.** `render_canvas` returns a PNG of the document as
   the canvas shows it, rendered by the engine with a CPU renderer (tiny-skia or
   vello_cpu), so it works standalone and in CI without a GPU. In an attached
   session, `screenshot_window` captures the real GPUI window. The first is
   also the basis for canvas snapshot tests (audit CQ-017e).
3. **New: MCP notifications and resources.** Publish engine events (#46) as MCP
   `notifications/resources/updated` for the document, job, frame and device
   snapshots, so agents can wait instead of polling.
4. **Later: workflow commands** that wrap common sequences (for example
   "prepare and frame the current design") while keeping the attended
   Arm/Start step. Add these after the services split (#47) so they are thin.
5. Add to AGENTS.md's definition of done: a GUI feature is not done until its
   `Command` exists and has a CLI or MCP test alongside the in-process UI test.

## 6. Managing GPUI risk

- **Pin and own the Linux backend.** Move `vendor/` to the
  `ricnewton/gpui-pre-linux` fork with a git-pinned `[patch]` (#42). Offer the
  X11 FP16.16 fix upstream.
- **Upgrade on purpose, not weekly.** Move `gpui-pre`/`gpui-kit` forward about
  once a month on a branch, with the in-process UI tests as the gate. Switch to
  Zed's official crates once `zed-industries/gpui` publishes and has a release
  policy. Re-check whether our patches 0003/0004 can become upstream extension
  points at that point.
- **Use GPUI Kit components** where they replace hand-built widgets (inputs,
  menus, tables, tooltips). Less of our own code to port or maintain.
- **Exit triggers.** Revisit this decision if any of these happen: no official
  GPUI release by mid-2027; a GPUI upgrade costs more than a week twice in a
  row; we need a fifth Linux patch; or accessibility becomes a requirement. If
  triggered, the fallback is egui, ported panel by panel against the
  view-model layer.

## 7. New tickets proposed

| Ticket | Phase | Depends on |
| --- | --- | --- |
| Framework-neutral `crates/ui-model` view models; move drafts and retry state out of `Studio` (pilot: text panel) | 3/4 | #45, #46 |
| "One way in": GUI mutates only through `Command`; test guards it | 3 | #46, #47 |
| Attached UI commands: `ui_state`, `set_tool`, `set_view`, `open_panel`, `focus_object` | 5 | ui-model |
| `render_canvas` (CPU, standalone) and attached `screenshot_window`; reuse for canvas snapshot tests | 2/5 | #45 |
| MCP resource notifications from engine events | 3 | #46 |
| Monthly GPUI upgrade cadence and exit-trigger check | 9 | #42 |

## Sources

- Zed moving GPUI to its own repository: [AlphaSignal, 23 Nov 2026](https://alphasignal.ai/news/zed-breaks-gpui-out-of-its-editor-monorepo-into-a-standalone-rust-package);
  [zed-industries/gpui issue #4](https://github.com/zed-industries/gpui/issues/4);
  [crates.io release discussion #55271](https://github.com/zed-industries/zed/discussions/55271);
  [DEV: check the package source before switching](https://dev.to/panditshivam/gpui-has-a-new-repo-check-the-package-source-before-switching-22f6)
- [longbridge/gpui-fast](https://github.com/longbridge/gpui-fast) (layout engine rework, benchmarks)
- crates.io API for every version and date in section 2 (queried 5 Dec 2026)
- egui: [0.38.0 release](https://newreleases.io/project/github/emilk/egui/release/0.38.0), [0.34.0 text stack](https://newreleases.io/project/github/emilk/egui/release/0.34.0), [egui_kittest](https://docs.rs/egui_kittest)
- Iced: [0.14.0 release](https://github.com/iced-rs/iced/releases/tag/0.14.0), [development status thread](https://discourse.iced.rs/t/just-wondering-how-iceds-development-is-coming-along/1197)
- Slint: [1.17 release (MCP server)](https://slint.dev/blog/slint-1.17-released), [releases](https://github.com/slint-ui/slint/releases), [royalty-free licence 2.0](https://unpkg.com/slint-ui@1.12.0/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md)
- Linebender: [2026 Q1 update](https://linebender.org/blog/tmil-25/)
- Earlier internal work: October framework review, [ADR 0001](../adr/0001-gpui-gui-framework.md), code quality audit (CQ-005, CQ-008, CQ-009, CQ-016, CQ-020)
