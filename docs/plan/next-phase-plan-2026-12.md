# Lasercraft: review and next-phase plan (December 2026)

Prepared 5 December 2026. This plan is built from five inputs, all kept next to it in
`review-2026-12/`:

| Input | What it is |
| --- | --- |
| e2e-test-report.md | Hands-on test of the GPUI app against the simulator under Xvfb: 55 issues (`E2E-xxx`) |
| studio-gap-review.md | Review of the xTool Studio reverse-engineering corpus and what Studio does that we don't (`STU-xxx`), plus 13 VM RE tasks |
| code-quality-audit.md | Architecture, code quality, tests, CI and repo audit (`CQ-xxx`) |
| laser-tools-research.md | LightBurn 2.2, xTool Studio 1.11, Glowforge, Rayforge and others compared with Lasercraft |
| codex-history-summary.md | Summary of the 1,126 Codex sessions (9–28 Oct): decisions, preferences and unfinished items |

Screenshots from the test run are in the project files (`review-2026-12/screenshots/`), deliberately not
committed (see section 4.2 on evidence in git).

---

## 1. Where we are

**The short version:** the engine underneath is better than it feels, but the app is not yet
pleasant to design in, the text tool is the weakest part, the test suite is red with no CI, and the
repository is dominated by evidence rather than product.

What genuinely works today (seen in the test run, not just claimed):

- Discovery and connect to the simulator, device status, Distance auto-measure, Mark area.
- Drawing rectangles, circles, lines, polygons and stars; move, side/corner resize, numeric X/Y/W/H,
  duplicate, copy/paste, group, flip, arrange, undo/redo, marquee and shift-select.
- SVG, PNG and JPG import; Score/Cut/Engrave settings; framing of plain-shape designs.
- The full Process flow: check screen, path playback, upload, device Start, Pause/Continue/Resume,
  Cancel and Complete, with the simulator drawing the same geometry as the document.
- Save/reopen, unsaved-changes prompt, project tabs and sheets.
- Under the hood: a GPUI-free core library, a genuinely independent simulator, byte-exact Score/Cut
  G-code against Studio fixtures, 3,069 passing tests, near-clean Clippy.

What is wrong, in order of how much it hurts:

1. **Text is far from usable** (E2E-001…012, STU-001…008, CQ-023). The model holds only text, font and
   size; input is single-line printable ASCII and non-ASCII characters are silently dropped; text is
   edited through a form with "centre X / baseline Y" fields rather than on the canvas; typing after
   placing text fires tool hotkeys; no alignment, spacing, multiline, curve, weld or convert-to-path;
   framing refuses any design with text in it.
2. **Basic editor tools are missing or narrow** (E2E-027…036, STU-009…035): no pen tool or node editing
   in the GUI, no rotate handle (and rotating a rectangle turns it into "Curve #1"), align/distribute only
   for rectangles, no snapping, no arrow-key nudge, no booleans, offset or arrays.
3. **Unsafe or misleading processing results** (E2E-013, E2E-014, E2E-015, E2E-016): an engrave fill near
   the bed edge is uploaded although its overscan leaves the bed, and the app then reports "Complete";
   multi-pass engrave is accepted in the editor and refused only on the Process screen; Preview fails on
   first click and is a thumbnail; an invalid field locks all other selection.
4. **Clunky feel** (E2E-018…026, E2E-037…042): layout jumps when panels appear, tooltips render in the
   wrong corner, errors appear as one truncated line under Distance, internal jargon throughout,
   Distance is lost on tab switch, no jog control, no offline materials on a fresh install.
5. **Engineering baseline** (CQ-001…004): 23 failing tests, `./check.sh` cannot pass at HEAD, no CI, no
   pinned toolchain, a debug test build needs more than 55 GB of disk, undocumented system packages.
6. **Structure** (CQ-005…009, CQ-020): the GUI is one 228-field `Studio` object that polls the engine
   every 100 ms through a shared mutex (the likely root of "Session busy" errors and flaky tests); the
   engine is a few god objects; CLI/MCP/GUI share 132 string action names with hand-written schemas.
7. **Repository weight and process** (CQ-018, CQ-019): 97.5 % of git bytes are `docs/` evidence
   (1.4 GB, 23.5 k files); the last 49 commits touched 584 evidence files and 41 source files.
   AGENTS.md encodes a heavy multi-model evidence process that the Codex history shows repeatedly
   stalled visible progress.
8. **Real-device items still open from October** (codex history): air assist late for the first ~5 cm
   of each cut, crosshair light lost after a cut, REL-008/019/024/025 not physically qualified, optimistic
   time estimate, cutting order travel.

### Lessons carried into this plan

From the Codex history and the reviews:

- Progress stalled every time agents built harnesses, evidence bundles and review packets instead of
  visible features. **Definition of done becomes: feature works in the real app window, has automated tests, CI is
  green.** No new evidence directories in git.
- Byte-parity is the right bar for the wire protocol and G-code. It is the wrong bar for editor
  features. Editor features are **observed in Studio, implemented independently, verified by use.**
- Simulator-green is not laser-green. After each big engine change, schedule a short attended
  physical check (Rich runs the physical Start; everything else is prepared beforehand).
- Ask Rich only for physical facts or decisions. Never ask him to drive UI the agent can drive.
- Rich's standing preferences: plain squashed commits without `feat:`/`fix:` prefixes; no builds in
  `/tmp`; UIs run headless/private; usability over confirmations; match Studio's layout first; no
  backwards compatibility; Rust only (no Python test wrappers); every physical operation attended.

---

## 2. Strategy

Keep **xTool Studio's layout and workflow as the UI baseline** (Rich's parity requirement), and adopt
**LightBurn's depth in the editor** (booleans, offset, node editing, arrays, snapping, layers, variable
text). Make the CLI/MCP and the simulator visible strengths; no other laser tool has them.

Order of work:

1. **Phase 0 – Green baseline and CI** (days). Nothing else is trustworthy until tests pass in CI.
2. **Phase 1 – Safety fixes and quick wins** (about 1 week, overlaps Phase 0). The three blockers and
   the cheapest high-annoyance items, so the app is safe and less frustrating while the bigger work runs.
3. **Phase 2 – Test infrastructure and repo diet** (1–2 weeks). In-process GPUI tests, snapshot tests,
   faster suite, evidence out of git.
4. **Phase 3 – Engine boundary refactor** (2–3 weeks, incremental). Typed commands, crate split,
   snapshot-publishing engine instead of polling.
5. **Phase 4 – Text tool rebuilt** (2–3 weeks). The first vertical slice on the new architecture.
6. **Phase 5 – Core editor tools** (3–5 weeks). Handles, snapping, node editing, booleans, offset,
   arrays, align for all kinds.
7. **Phase 6 – Production features** (ongoing). Layers, material test grid, kerf/tabs, image modes,
   trace, DXF, variable text/QR.
8. **Phase 7 – Real-device qualification** (attended sessions, slotted after Phases 1, 3 and 5).
9. **Phase 8 – M1 Ultra modules and differentiators** (later). Hot foil pen first (owned), then blade,
   pen, ink; MCP design assistant; generators.
10. **Phase 9 – Performance** (after Phase 8). Benchmarks, profiling-driven fixes and build-time
    budgets, so the app builds and runs fast. Build and CI speed work starts earlier, in #115.

Phases 3 and 4 deliberately overlap: the text tool is the pilot for the new engine/GUI boundary, so the
refactor is proven on a real feature rather than done in a vacuum. Phases 4 and 5 can run in parallel
once Phase 3's typed command layer exists.

Sizes below: **S** ≤ 1 day, **M** 2–5 days, **L** 1–3 weeks (agent working time, not calendar).

---

## 3. Phase 0 – Green baseline and CI

Goal: `cargo test` and strict Clippy pass in GitHub Actions on every push, on a pinned toolchain.

| # | Work | Refs | Size |
| --- | --- | --- | --- |
| 0.1 | Add `rust-toolchain.toml` (1.97 + clippy + rustfmt); fix the two new Clippy lints (`material_context.rs:499`, `tests/automation.rs:306`) | CQ-003 | S |
| 0.2 | Add debuginfo profiles (`[profile.dev] debug = "line-tables-only"`, deps `debug = false`, test profile to match) so the test build fits on a normal disk and a CI runner | CQ-001, E2E-047 | S |
| 0.3 | Fix the 3 deterministic failures: two `observed_air` tests now get `device_busy` (likely from "Let Process wait for passive head-position reads"), `device_enrollment` gets `target_out_of_bed` after homing to (0,0) (likely from "Add guarded homing") | CQ-002 | S–M |
| 0.4 | Replace HOME-path sniffing in the 16 reliability tests with one explicit isolation env contract shared by `check.sh` and `scripts/reliability-isolated.sh`, so `./check.sh` can pass | CQ-002 | S |
| 0.5 | Fix or quarantine (with an issue) the 2 flaky tests (`frame_session` identity failure, raw-websocket-at-limit); make `multi_adapter` skip clearly when `dummy` links are unavailable | CQ-002, CQ-025 | S |
| 0.6 | GitHub Actions: lint job (fmt, clippy) and isolated test job (the drafted workflow in the audit §6.3), with rust-cache | CQ-003 | S–M |
| 0.7 | README "Prerequisites" and `scripts/bootstrap-ubuntu.sh` (libxkbcommon-x11-0, iproute2, xdg-desktop-portal, Xvfb/xdotool for journeys) | CQ-004, E2E-019 | S |
| 0.8 | Rewrite AGENTS.md as a one-page engineering guide: build, test, layering rules, definition of done, safety rules, commit style. Remove model-orchestration rules, owner paths and evidence rituals. Archive campaign/handoff docs under `docs/archive/` | CQ-019 | S |
| 0.9 | Port the Python test-orchestration wrappers that crept back in to Rust (or delete them if unused) | codex history #11 | S–M |

Exit: CI green on `main`; full suite under 15 min; build fits in 14 GB.

---

## 4. Phase 1 – Safety fixes and quick wins

These are independent of the refactor and make the app safer and less frustrating now. Each should
land with a regression test.

### 4.1 Blockers and correctness

| # | Work | Refs | Size |
| --- | --- | --- | --- |
| 1.1 | **Refuse (or clip) jobs whose motion, including engrave overscan, leaves the bed**, with a clear message on the editor and Process screens. Never report "Complete" for a job the device ran as a fallback. Add the bed-bounds check to the planner output, not just the artwork bounds | E2E-013 | M |
| 1.2 | **Framing for Text and Line objects** (frame their outline/bounds like any other shape) and replace the raw `invalid_frame_plan` error with a user message | E2E-002 | S–M |
| 1.3 | Stop silently dropping characters in the text field: until Phase 4 lands, at least show a message. (The real fix, full Unicode, is 4.2) | E2E-001 | S |
| 1.4 | Validate settings at the point of entry: refuse Engrave passes > 1 in the editor (or implement multi-pass engrave), clamp/refuse power > 100 with a message beside the field, and never let an invalid draft block selecting other objects | E2E-014, E2E-016 | S–M |
| 1.5 | Preview: fix the "Session busy; preview was discarded" first-click failure and make Preview a proper full-size view (fold the path playback in) | E2E-015 | M |
| 1.6 | Rotation: keep primitives as their kind with a rotation transform instead of converting to "Curve", keep the angle field showing the angle | E2E-028 | M |
| 1.7 | Align "left/right/…" must align to the selection bounds (or a clearly marked key object), not to the last-selected object | E2E-029 | S |

### 4.2 Quick wins on feel

| # | Work | Refs | Size |
| --- | --- | --- | --- |
| 1.8 | Arrow-key nudge (1 mm, Shift 10 mm, Ctrl 0.1 mm); Backspace deletes; Escape and clicking off-bed deselect | E2E-030, 032, 033 | S |
| 1.9 | Tooltips beside the control, not bottom-left | E2E-038 | S |
| 1.10 | Stop layout jumps: reserve space for the text panel and filter chips; fixed-height selection toolbar | E2E-037 | S–M |
| 1.11 | One message/toast area with severity colours, dismiss and auto-clear; move import/clipboard/status messages out of the Distance field | E2E-023, clunky UX | M |
| 1.12 | Plain-language pass over all user-visible strings (remove "invalid_frame_plan", "physically unqualified", "Retained placement", "no archive review", etc.; keep details behind a Details link) | E2E-024 | S–M |
| 1.13 | Distance belongs to the machine/material, not the document tab; keep it on tab switch. Add a jog control (arrows + step size) and park the head somewhere measurable after a job | E2E-018 | M |
| 1.14 | Bundle an offline starter material set (birch, MDF, acrylic, card at the M1 Ultra 20 W recipes) so a fresh install isn't stuck at 1 % power; fix `material load` to accept the tracked fixture | E2E-017, E2E-055 | M |
| 1.15 | Drawn shapes and imported SVG get the same default operation; default to a sensible power once a material is chosen | E2E-048 | S |
| 1.16 | Multi-selection X/Y/W/H edits the combined bounds | E2E-031 | S–M |
| 1.17 | File dialogs: start in Documents, use `.lcraft` consistently, report an error when no portal is available; Export SVG checks for bitmaps before the dialog | E2E-019, 045, 046 | S |
| 1.18 | Simulator: remove the 1-hour lifetime cap for manual runs, fix the broken-pipe panic, stop the operator controls jumping, label simulated devices as "Simulator" in the device picker | E2E-051…053, E2E-025 | S |
| 1.19 | Bed fit: "fit" shows the whole bed above the status bar | E2E-036 | S |

---

## 5. Phase 2 – Test infrastructure and repository diet

### 5.1 Tests

| # | Work | Refs | Size |
| --- | --- | --- | --- |
| 2.1 | `lasercraft-testkit` crate: isolated env, fixture fonts, in-memory simulator host, simulator process spawner, manual clock, CLI/MCP drivers. Delete the 30 `#[path]` includes and 54 `allow(dead_code)` | CQ-014 | M |
| 2.2 | One integration test binary per crate (from 299 executables); adopt `cargo-nextest` with a serial `host-network` group and JUnit output. Target: full suite under 4 min on 4 cores | CQ-014, CQ-015 | M |
| 2.3 | Route timeouts through the existing `TransportTime`/`PlaybackTime` seams with a manual clock; remove real sleeps from tests (169 call sites) | CQ-015 | M |
| 2.4 | **In-process GPUI UI tests** with GPUI's `TestAppContext`/`VisualTestContext` (click, keystroke, resize). Start with: draw a rectangle, place and type text, Process to the in-memory simulator. Every GUI change from here on comes with one | CQ-016 | M |
| 2.5 | `insta` snapshot tests: every example project → planned job; every SVG fixture → document; exported SVG; MCP `tools/list`. This is the safety net for Phase 3 | CQ-017 | M |
| 2.6 | `proptest` invariants for transforms, flip, align/distribute, units, path ordering, save→load identity | CQ-017 | M |
| 2.7 | Nightly workflow: fuzz targets (`svg_import`, project load, envelope/upload decoders, MCP line reader), `cargo-llvm-cov` report, `cargo deny`, and about five Xvfb smoke journeys (drop tesseract OCR in favour of test hooks) | CQ-016, CQ-017, CQ-022 | M |
| 2.8 | Port the useful native journeys from `verification/` to in-process tests or the nightly smoke set; retire the rest | CQ-016 | M |

### 5.2 Repository diet

| # | Work | Refs | Size |
| --- | --- | --- | --- |
| 2.9 | Freeze new evidence in git (from Phase 0). CI artefacts carry run evidence with 30-day retention | CQ-018 | S |
| 2.10 | Move `docs/verification` and large binaries to a private `lasercraft-evidence` repo or release assets, with a tracked index (name, date, commit, sha256, URL, summary). **Rewriting history needs Rich's explicit approval** | CQ-018 | M |
| 2.11 | Move `lab/`, `device-service/` and the Studio-VM tooling to a `lasercraft-research` repo; gate evidence collectors in `src/` behind a feature or move them to testkit; remove the test/oracle env hooks from production binaries | CQ-013, CQ-024 | M |
| 2.12 | Restructure `docs/` into architecture / product / protocol / adr / archive; replace `feature-matrix.md` and the reliability register with issues | CQ-019 | S–M |
| 2.13 | Replace the vendored GPUI Linux backend with a git-pinned `[patch]` (and offer the X11 fixed-point fix upstream) | codex history, CQ-022 | S |
| 2.14 | Delete old `archive/pre-squash-*` and `backup/pre-squash-*` branches (with Rich's OK) | codex history #13 | S |

---

## 6. Phase 3 – Engine boundary refactor (incremental)

The audit's verdict is to refactor along feature paths, not as a big-bang rewrite. Each step keeps CI
green and is protected by the Phase 2 snapshots.

| # | Work | Refs | Size |
| --- | --- | --- | --- |
| 3.1 | **One typed `Command`/`Query`/`Event` enum** with `schemars`-generated MCP schemas; CLI parses it (named flags instead of opaque JSON); GUI sends the same values. Removes the 132 string action names and hand-written MCP schemas | CQ-009, E2E-054 | M |
| 3.2 | Split the workspace into crates in dependency order: `model/geom` → `plan` → `xtool` (protocol/transport) → `engine` → `app` (GPUI), `cli`, `mcp`, plus the existing simulator. Enforce direction with crate boundaries | CQ-008 | M–L |
| 3.3 | **Engine actor publishing immutable, sequence-numbered snapshots** through a watch channel, with typed events; commands through a queue; no UI-thread locks. Delete the 100 ms poll loop and the "document stayed busy" timeouts as each panel moves over | CQ-006, CQ-020 | L |
| 3.4 | Split `SessionHandle` and the misnamed `DeviceService` into Document, Device (connection), Job/Framing and Library services with named fields; one structured-cancellation and shutdown path | CQ-007, CQ-020 | L |
| 3.5 | `Machine` trait at the xTool boundary (capabilities, connect/status stream, frame, submit, pause/stop, settings); the simulator implements it for tests. Opens the door to other machines later | CQ-021 | M |
| 3.6 | Fresh project format version; convert examples and fixtures once; delete v1–v21 migrations and `Legacy*` wire types (keep only real firmware-legacy device paths, renamed by behaviour) | CQ-012 | M |
| 3.7 | Typed domain errors (`thiserror`) with stable codes for adapters | CQ-010 | M |

---

## 7. Phase 4 – Text tool rebuilt (top product priority)

Built as the first vertical slice on the new boundary: new model in `model`, commands in the typed
enum, its own GPUI entity driven by snapshots, in-process UI tests from day one. Before building, do VM
task RE-02 (section 12) to pin Studio's ranges and behaviour; it is one short session.

### T1 – Core editing (makes text usable)

| # | Work | Refs | Size |
| --- | --- | --- | --- |
| 4.1 | New text model: paragraphs and runs; alignment; letter and line spacing; font identity by family + style + PostScript name (hash as a hint only); cached outlines saved in the project so missing fonts never lose artwork | CQ-023, STU-001, STU-006 | M |
| 4.2 | **Full Unicode**: drop the ASCII validator; per-run script/direction detection (harfrust already shapes); font fallback chain with a visible missing-glyph warning; paste and IME | E2E-001, STU-007 | M |
| 4.3 | **Inline on-canvas editing**: click to place a caret, type in place, selection, cut/copy/paste within text, word-level undo, Escape/click-away commits, double-click re-enters. Placement starts at the click (not centred), stays on the bed. Typing never triggers tool hotkeys while editing | E2E-003…005, E2E-010, STU-002 | L |
| 4.4 | Multiline (Enter), left/centre/right alignment, letter spacing, line height; all live with one undo step per change (no Done button) | E2E-006, E2E-007, STU-001 | M |
| 4.5 | Properties in the right panel when text is selected; font picker grouped by family with style/weight, preview in its own face, search, recents/favourites; Size in pt and mm; resize keeps aspect and updates Size | E2E-008, E2E-011, E2E-012, STU-006 | M |
| 4.6 | Bundle a small open-licence font set (Lato default, a script, a slab, a monospace, a stencil) so installs and tests match | STU-006 | S |
| 4.7 | Hit-testing on the text box, not just glyph outlines | E2E-009 | S |
| 4.8 | Text defaults to Score like Studio (checked in the Studio walk-through), with Fill/Engrave and Cut one click away; framing and Process handle text (with 1.2) | STU-T2 | S |

### T2 – Laser-specific (makes text good)

| # | Work | Refs | Size |
| --- | --- | --- | --- |
| 4.9 | **Weld as a live text property** (union of overlapping glyphs; needs booleans, 5.5) | STU-004 | M |
| 4.10 | Convert to path (one compound path, or per letter) and split letters | STU-005 | S–M |
| 4.11 | Upper-case toggle | STU-001 | S |
| 4.12 | **Curve** (bend to arc with one slider/handle) and **text on path** (attach to any path, side, start offset, detach) | STU-003 | L |
| 4.13 | Single-line (stroke) fonts – Hershey/SVG stroke fonts – for fast scoring and later for pen/foil/blade | STU-008 | M |

### T3 – Robustness and extras

| # | Work | Refs | Size |
| --- | --- | --- | --- |
| 4.14 | Missing-font flow on open: replace font, or keep cached outlines | STU-006 | S–M |
| 4.15 | Text box modes: auto width, fixed width with wrap, auto fit | STU-001 | M |
| 4.16 | Vertical writing / RTL override; warp envelopes (xTool 1.8 parity) | STU-007, STU-027 | M |

Exit for T1: Rich can click on the canvas, type "Café – 2026" on two lines, centre it, change font and
spacing live, and process it – without touching a form field.

---

## 8. Phase 5 – Core editor tools

Use established crates rather than custom geometry (`i_overlay` for booleans/offset, `kurbo` for curves).

| # | Work | Refs | Size |
| --- | --- | --- | --- |
| 5.1 | **Full transform handles**: all 8 resize handles, rotate handle, Shift proportional, Alt from centre, Shift-rotate in 15° steps | STU-016, STU-017 | M |
| 5.2 | **Snapping and smart guides**: grid, object edges/centres, nodes; ruler guides; toggle | STU-018, E2E-034 | M |
| 5.3 | **Align/distribute for every object kind** and groups, to selection or key object | STU-019, E2E-029 | S–M |
| 5.4 | **Pen tool in the GUI** (straight and Bézier) and **node editing** (move/add/delete, corner/smooth/symmetric, break, join, close, simplify) | STU-009, STU-010, E2E-027 | L |
| 5.5 | **Booleans**: unite, subtract, intersect, exclude, divide; weld for multi-object union (`i_overlay`; Studio's glue is already traced in `pathkit-geometry.md`) | STU-011 | M |
| 5.6 | **Offset / outline**: inward/outward, round/miter/bevel corners, for vectors and text | STU-012 | M |
| 5.7 | **Grid and circular arrays** | STU-022 | M |
| 5.8 | Rounded-rectangle creation and corner-radius field (round, inverted, chamfer) | STU-014 | S–M |
| 5.9 | Lock/hide per object, select same, delete duplicates, compound path make/release, trim tool | STU-013, 015, 020, 029, 030 | M |
| 5.10 | Placement helpers: centre on material/work area, fit; pan tool that pans (not a menu) | STU-031, E2E-035 | S |
| 5.11 | Colour per operation on the canvas (Score/Engrave/Cut distinguishable) | E2E-040 | S |
| 5.12 | Left rail: label or tooltip every icon, remove "unavailable" slots until they exist; star/polygon options in the toolbar not floating over the bed; hotkey list | STU-100, STU-032, E2E-039 | S |
| 5.13 | Undo history panel (LightBurn 2.1) | research P3 | M |

---

## 9. Phase 6 – Production features

Ordered by value to Rich's actual making (signs, boxes, gifts on an M1 Ultra).

| # | Work | Refs | Size |
| --- | --- | --- | --- |
| 6.1 | **Layers / cut list** (colour = layer = settings), reorder, output toggle; coexists with per-object overrides | STU-021, research P2 | L |
| 6.2 | **Material test grid** (power × speed with labels) and focus test; wire up "Click to start grid test" | STU-060 | M |
| 6.3 | **Kerf offset** on closed cuts (control already drawn, disabled); tabs/bridges; overcut; lead-in | STU-061, 062, 064 | M–L |
| 6.4 | **Image modes**: threshold + dithers (Floyd–Steinberg, Jarvis, Stucki, Atkinson, ordered), brightness/contrast/gamma, invert, sharpen; densities beyond 60 lines/cm; scan angle; transparent PNGs | STU-041…043, 047, E2E-043, E2E-044 | L |
| 6.5 | **Trace image** to vector (outline and centre-line) with `vtracer` | STU-040 | M |
| 6.6 | Fill options: scan angle, crosshatch, offset fill, one-way vs bidirectional | STU-063 | M |
| 6.7 | **Import**: DXF (`dxf` crate), PDF/AI vectors; relax the strict SVG importer to warn rather than refuse (root transforms, common styles) | STU-050…052, E2E-049 | M–L |
| 6.8 | **Open Studio `.xs` projects** (format partly documented; finish with RE-10) | STU-053 | M |
| 6.9 | User-editable material recipes, favourites | STU-068 | M |
| 6.10 | Variable text (serials, dates, CSV merge) and QR/barcode objects (`qrcode`, `barcoders`) | STU-025, 026 | M |
| 6.11 | Nesting (bounding-box pack first, true-shape later) | STU-023 | M–L |
| 6.12 | Crop, clipping mask | STU-028, 044 | M |
| 6.13 | Autosave / crash recovery | STU-056 | S–M |
| 6.14 | Time estimate calibration against real runs (2 min estimated vs 3 min actual on 24 Oct) | codex history #6 | S–M |
| 6.15 | Live job progress on the artwork during processing | E2E-021 | S–M |

---

## 10. Phase 7 – Real-device qualification (attended)

Every physical operation is attended and Rich presses the physical Start. Agents prepare everything
(build, project, expected results, checklist) so a session is short. Slot one session after Phase 1, one
after Phase 3 (the engine refactor is exactly the kind of change that regressed the real device in
October), and one after Phase 5.

| # | Work | Refs |
| --- | --- | --- |
| 7.1 | **Air assist late for the first ~5 cm**: compare Studio's full job-start sequence (priming/delay before the first powered move) in the VM with a captured job, then fix and verify on a test cut | codex history #1 |
| 7.2 | **Crosshair light lost after a cut**: find Studio's post-job step (capture Studio's end-of-job traffic), implement, verify | codex history #2 |
| 7.3 | REL-008 (cancel then re-mark disconnects), REL-019 (framing near the bed edge), REL-024 (framing should not require the head inside the work area; return to cached position like Studio), REL-025 (regional framing) | reliability register |
| 7.4 | Physical homing; cutting-order travel (bottom-left zig-zag) per `framing-regions-and-ordering.md` | codex history #4, #5 |
| 7.5 | Resume the SodaStream box as the acceptance project once 7.1–7.3 pass | codex history #12 |

---

## 11. Phase 8 – M1 Ultra modules and differentiators

| # | Work | Refs |
| --- | --- | --- |
| 8.1 | **Hot foil pen** (owned since October with foil and electrostatic mat): RE-03 module switching, then implement; attended trial | STU-082, STU-085 |
| 8.2 | Blade cutting, pen drawing (single-line fonts from 4.13 matter here), then ink (ownership to confirm) | STU-080, 081, 083 |
| 8.3 | **MCP design assistant**: "describe it and Claude draws it" through the existing MCP – a differentiator no competitor has without a vendor cloud | research P3 |
| 8.4 | Generators: finger-joint box from material thickness, puzzles, tags | research P3 |
| 8.5 | Camera / phone-photo background placement (needs protocol RE) | STU-086 |
| 8.6 | Dark mode, customisable shortcuts, measure tool | STU-035, research P3 |

---

## 11a. Phase 9 – Performance

Goal: Lasercraft builds fast and feels fast, and stays that way. Making the build and CI fast is
already #115 (Phase 2); this phase adds measurement of the running app and budgets that stop either
from regressing.

| # | Work | Issue | Size |
| --- | --- | --- | --- |
| 9.1 | Criterion benchmark suite: planner, toolpath/G-code generation, text shaping, rendering and frame time, file load, app startup; results tracked in CI with regression alerts | #130 | M |
| 9.2 | Profile and fix the hot spots the benchmarks and real sessions show, preferring less work and less code over caches; one sub-issue per hot spot with before/after numbers | #131 | L |
| 9.3 | Build-time budgets (PR CI, full suite, clean and incremental build, binary size) checked in CI, building on #115 | #132 | S |

Exit: every area above has a benchmark guarding it in CI, and CI flags a run over budget.

---

## 12. Reverse-engineering tasks for the Studio VM

The corpus is deep on protocol and G-code but almost never observed Studio's editor in use. These are
short, offline VM sessions (no cutter unless stated). The VM is on Rich's Linux host, so they need a
session on that machine. Full list and questions in studio-gap-review.md §4.

| Order | Task | Feeds |
| --- | --- | --- |
| 1 | **RE-01 panel and menu screenshot atlas** for every object kind, menu, context menu and settings page | Whole plan; UI parity |
| 2 | **RE-02 text tool walk-through** (spacing, alignment, curve, weld, convert, path text, box modes, non-Latin, missing font) | Phase 4 |
| 3 | Studio job-start and end-of-job sequences (air priming, crosshair restore) – needs the cutter, attended | 7.1, 7.2 |
| 4 | RE-03 module switching (blade/pen/foil/ink) offline | Phase 8 |
| 5 | RE-04 material test array; RE-05 kerf/tabs/overcut; RE-06 bitmap modes; RE-07 fill options | Phase 6 |
| 6 | RE-08 arrays/nesting/offset/boolean dialogs; RE-09 node editor; RE-11 snapping/guides/layers | Phase 5 |
| 7 | RE-10 `.xs` project format | 6.8 |

Rule for editor RE: one page per feature – what Studio shows, what it does to three example inputs, what
Lasercraft will do. No byte-parity requirement for editor geometry.

---

## 13. How to manage the work

**Recommendation: GitHub Issues + a GitHub Project board**, in `ricnewton/lasercraft`.

Why this over Jira or a markdown backlog:

- It lives next to the code and PRs: an issue closes when its PR merges, and CI status shows on the PR.
- Agent sessions (Claude here, Codex, others) can create, update and close issues through the GitHub
  API without extra accounts or connectors, and every change is visible to Rich in one place.
- Projects gives a simple board (Todo / In progress / In review / Done), a table view with custom
  fields, and roadmap view by phase – enough for a one-person project, without Jira's ceremony.
- Free for private repos.

Proposed setup:

- **Milestones = phases** (Phase 0 … Phase 9).
- **Labels**: `area:text`, `area:editor`, `area:processing`, `area:device`, `area:simulator`, `area:infra`,
  `area:ux`, `area:import`; `type:bug`, `type:feature`, `type:refactor`; `severity:blocker/major/minor`;
  `needs:re` (needs a Studio VM session), `needs:attended` (needs Rich at the laser).
- **Project fields**: Priority (P0–P3), Size (S/M/L), Phase.
- **One issue per row** in this plan (about 120), each linking back to its source IDs (`E2E-013`,
  `STU-011`, `CQ-006`…) so the review files remain the detailed reference. Big rows (for example 3.3,
  4.3) become tracking issues with sub-issues.
- **Issue template**: problem, what done looks like (user-visible behaviour), tests required, refs.
- **Definition of done**: merged PR, CI green, in-process test for any GUI change, and for a new or
  changed user workflow a native pointer/keyboard journey on a private display against the standalone
  simulator (the nightly smoke set grows with each workflow). Studio matching-state comparison where a
  VM observation exists for that workflow. Issue closed. No
  evidence directories.
- The reliability register's open REL items and the 40 "unresolved feature dispositions" in
  `docs/design/specs/studio-discovery-index.md` migrate to issues; then those documents are archived.

Alternative if Rich wants a nicer UI: **Linear** (fast, keyboard-driven, has a GitHub integration and an
MCP connector). It adds an account and a sync point, so I'd only switch if the GitHub board feels clunky.

Not recommended: Jira (heavy for one person), or keeping the backlog as markdown in the repo (which is
how status got buried in campaign documents last time).

---

## 14. Decisions needed from Rich

1. **Approve the phase order**, in particular doing Phase 0–2 (about 2–3 weeks of agent time) before the
   text rebuild, with the Phase 1 safety fixes landing immediately.
2. **History rewrite** to move ~1.4 GB of evidence out of git (2.10). Old history is preserved in an
   evidence repo first; every clone must be re-cloned afterwards.
3. **AGENTS.md rewrite** to a one-page engineering guide, dropping the multi-model orchestration rules.
4. **UI baseline**: keep Studio's layout, adopt LightBurn-level editor depth (recommended), or strict
   Studio-only parity.
5. **Studio version**: keep 1.9.11 pinned for protocol/G-code (recommended) but take editor ideas from
   current Studio (1.10/1.11).
6. **Project management**: GitHub Issues + Projects (recommended) or Linear. Once chosen, the issues can
   be created straight from this plan.
7. **VM access** for RE-01/RE-02: run them on Rich's machine through a remote session, when convenient.
