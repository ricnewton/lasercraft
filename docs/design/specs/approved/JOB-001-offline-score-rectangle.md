# JOB-001: independent offline Score rectangle preview

**Contract approved, 10 October 2026.** Coordinator `/root` approved this bounded implementation packet; Astra `/root/astra_planner` reviewed the pure compiler and independently ran its six tests, including both retained motion oracles. GUI integration acceptance additionally requires the stale-source safeguards and actual workflow checks below. This is an offline motion-body preview, not a complete or machine-ready job, and does not claim full Studio Preview parity.

Evidence: local fixture, X-position variation, motion structure, parameter and calibration derivation, and independently extracted oracles. Original normalized fixtures remain at [baseline](../../../../tests/fixtures/specs/draft/fixtures/JOB-001/rectangle-baseline.json) and [X+10](../../../../tests/fixtures/specs/draft/fixtures/JOB-001/rectangle-x-plus-10.json). Private native outputs and installed code are not implementation dependencies.

## Evidence and limits

The two native fixtures establish one unfilled axis-aligned Score rectangle, one pass, five closed endpoints ordered top-left → top-right → bottom-right → bottom-left → top-left, one G0 followed by four G1 moves, and S/F on the first G1. Emitted endpoints are at three-decimal precision. The observed inputs1% and20mm/s become S10/F1200; static normalization establishes power×10 and speed×60. These are numeric conversions, not physical output validation or universal machine-setting limits.

Both fixtures use factor1, X offset29/Y offset0 with `output = source - offset`. The29 is explained by the package red-cross default plus **offline zero-calibration fallback**. It is not a measured or universal device transform. Connected calibration, other factors/modes, repeat scheduling, path optimization and accessory/setup effects remain outside this contract.

## Pure compiler

`compile_score_rectangle(&Shape, ScoreSettings, PlanarTranslation) -> Result<ScorePreview, ScoreError>` in `app/src/score.rs`:

- Accept only a native Rectangle with nonzero ID, finite nonnegative X/Y and positive finite width/height. No file, network, native planner or controller mutation.
- `ScoreSettings { power_percent, speed_mm_s }`: local validation requires finite percent0..100 and finite speed>0. One pass and Score are fixed by this API; zero power is valid offline arithmetic, not a recommendation for processing. Arbitrary input limits are local policy, not claimed reference validation.
- `PlanarTranslation { x_offset_mm, y_offset_mm, provenance }` requires finite signed offsets and a closed provenance enum. `document_coordinates` requires zero offsets. `explicit_offline_translation` admits signed offsets and does not denote measured calibration. No implicit29 or transform inferred from device identity.
- All sums, subtractions and normalized settings must remain finite. Negative transformed coordinates are permitted for offline analysis; they do not imply physical travel validity. Reject arithmetic overflow or a rectangle whose emitted width/height collapses.
- Quantize XY by deterministic Rust fixed three-decimal formatting and normalize negative zero. Exact tie rounding is a declared local formatting policy; not independently established native behavior. Returned emitted points match serialized coordinates.
- Motion body is five LF-terminated lines: spaced `G0 X... Y...`, then four `G1 X... Y...`, first G1 additionally `S... F...`. S/F use deterministic plain decimal output; zeros normalize to0. This original textual formatting does not claim vendor byte equivalence (vendor compact output can omit trailing zeros).
- Result includes source rectangle/ID, displayed settings, explicit translation/provenance, normalized S/F, five emitted points and motion-body text. Errors are typed/static; no partial result.

Exclude all machine headers/tails, M/G198/accessory commands, Z/homing/origin controls, transport, upload, calibration queries and executable-job claims. No cached vendor preview or static fixture substituted for actual computation.

## Shared controller, automation and GUI

The read-only `preview_score_rectangle` action takes rectangle ID, settings and required translation. It resolves the rectangle from one shared controller snapshot and rejects an unfinished Vector edit or nonrectangle. Attached calls require current document ID/revision and fail stale before compilation. Return session document identity/revision alongside the result; do not change document, revision, dirty state, history, selection, import placement or device caches. Standalone and attached CLI/MCP use the same compiler/controller. Nested unknown fields are rejected. MCP describes this as read-only, local and idempotent even though it requires document guards.

Selected rectangle → existing Preview workflow plots **computed emitted points**, with a compact Score power/speed summary/editor and path length. Label Offline Score preview and document-coordinate/no-device-calibration provenance. Zero translation is the GUI default; no hidden29 profile or inferred calibration. Keep familiar canvas/return affordances rather than a debug console. Motion text is available in API results/tests. Other geometry may retain explicitly labelled abstract simulation; unsupported Score compilation must not silently substitute it. Physical Process/Framing/Upload stay unavailable.

A Preview click must use the document identity/revision associated with the visible selection, never replace old guards with newly fetched metadata. Settings changes recompile against the existing preview's source identity/revision. Tag cached preview with origin and settings; invalidate on edit, replacement, Undo/Redo or failed recompile. Before painting compare its origin with the atomic canvas snapshot so an intervening attached mutation cannot pair stale motion with a newer document/extent. Local view zoom may change drawing scale without changing the emitted geometry.

## Acceptance

1. Both independent retained oracles match all five emitted endpoints, order, S/F and closure. Baseline begins21.032/50.032 and reaches121.000/99.846 with explicit29/0 transform; X+10 increases every emitted X by10 and leaves Y/settings unchanged.
2. Zero and another signed translation prove no embedded29. Nondefault settings prove the numeric normalization; malformed/nonfinite/overflow/provenance/collapse cases fail deterministically. Exact body, command count, LF and negative-zero tests pass.
3. Shared action leaves all document/history metadata unchanged. CLI and MCP results match for the same guarded source; stale and unknown arguments fail without effect.
4. GUI stale selection/press, stale settings recompile, remote replacement and canvas-snapshot race regressions pass. Edit/Undo invalidates existing preview; reopening compiles current geometry.
5. Actual GUI journey imports/edits a rectangle, opens computed Score preview, changes settings, returns to editing, edits and previews again, and verifies Undo behavior. Screen evidence must show the computed path and labels; no native generation, cached preview or hardware action is used.
6. Targeted tests, fmt, strict Clippy and integrated suite pass. Complete job serialization and full reference Preview fidelity remain separate follow-ups.

Review completion: Astra re-reviewed the source-guard fixes: Preview classification uses the captured editor snapshot; compilation uses that origin; setting recompilation retains the preview origin; canvas painting checks its atomic snapshot before drawing. Six core tests and two GUI stale/edit/Undo tests passed independently. The coordinator's actual native-import/Preview/attached-edit/Undo journey is recorded in [`score-preview/result.json`](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/score-preview/result.json); Astra inspected the compiled-path screenshot and the shared CLI/MCP regression. No remaining code-review blocker was found. Coordinator final integrated checks passed: 183 tests, formatting and strict all-target/all-feature Clippy. See [verification](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/score-preview/README.md). This review makes no new hardware or full Studio UI-parity claim.
