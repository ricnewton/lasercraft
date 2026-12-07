# Basic Rectangle creation and shared atomic selection

Contract date: 11 October 2026. This covers ordinary editor Rectangle creation in the pinned Studio1.9.11 M1 Ultra context, independently implemented in Lasercraft. Machine marking Rectangle, rounded corners and general affine transforms are separate features.

The frozen [reference](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/studio-discovery/rectangle-creation-reference/README.md) records genuine disconnected pointer/key input, passive model observations, actual Undo/Redo and native Save/close/Open. The [literal corpus](../../../../tests/fixtures/specs/editor/rectangle-reference-corpus.json) contains eight observed physical cases, with the [original native archive](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/studio-discovery/rectangle-project-fixtures/README.md) independently inspected using standard ZIP/JSON libraries. Reference world bounds use local canvas coordinates; they are not global CDP pointer positions. Exact pointer-to-mm origin calibration remains unknown.

## Observed behavior

Rectangle normal/reverse drags normalize corner bounds into positive width/height. Shift pressed only at release makes equal axes using horizontal extent. Four-by-four CSS pixels discard while six-by-four admit at two observed zooms; zero-axis accepted shapes have a 0.01mm physical minimum. The exact five-pixel boundary and zero-dy Shift sign follow the existing common source analysis, not fresh runtime observation. CSS admission happens before the physical minimum is applied.

Escape and a Rectangle-to-Circle `C` switch finish an admissible pending Rectangle before pointer-up; later release makes no duplicate. Ordinary creation selects the new RECT, shows Score1%/20mm/s/one pass despite the previous square being Cut1%/16mm/s/one pass, and plain creation has actual one-step Undo/Redo restoring the same identity. RECT has radius0 and a closed path. A separately authored Rectangle survived native Save/close/Open with the same identity and six-decimal geometry. Empty Distance in that separate project is reference state, not inherited Distance10 from the baseline.

Lasercraft retains its existing Rectangle model for this unrounded positive-bounds subset. Since the 20 October [editing-defaults change](../../../architecture/application-library-storage.md#remembered-editing-defaults--20-october-2026), a fresh Rectangle uses the remembered operation and profiles, preserving prior siblings and their settings. This supersedes the original new-object Score default. Native `.lcraft` persistence is separately verified; the Studio archive is reference evidence and does not establish XS compatibility.

## Shared typed creation contract

Keep legacy `add_rectangle` unchanged, including its existing selection/history behavior. Add explicit `create_rectangle` with finite x/y, positive width/height and a checked `expected_selection_epoch`. Attached CLI/MCP also require current document/revision guards; standalone MCP exposes the same checked controller action against its own controller. Strict schemas reject unknown fields, public tokens, missing required guards and malformed geometry before publishing state.

The action atomically creates and selects one shape in one document revision and history transaction. Check resource/ID/selection-epoch limits before mutation. Undo restores the preceding whole document/selection; Redo restores the same new ID and selected Rectangle. Geometry and default settings use independent corpus expectations. Invalid, stale or exhausted operations preserve the document, selection, history and dirty state. Actual CLI/MCP process tests are required; direct core calls alone do not qualify adapters.

Native gestures use a private process-local token bound to kind, nonce, document ID/revision and selection epoch. Generalize pending authority without exposing it to JSON. Finish validates and consumes matching authority and dispatches the same typed `create_rectangle` operation under one Session lock; never clear authority then reacquire a lock to create. Ellipse compatibility wrappers must not reinterpret a Rectangle token. Either pending kind excludes incompatible mutation/Save/Process/marking admission and first write while allowing read-only live observations. Matching cancellation cannot clear a newer gesture.

## GPUI acceptance

Use measured canvas origin, dimensions, actual scale and layout generation for the entire gesture. Overlay hover is distinct from geometric in-bed position. Reserve begin/finish ownership and deferred tool transitions before asynchronous work; Escape/switch finalizes the latest accepted position/modifier sample exactly once. Keep preview noninteractive and outside persistent document/history/export.

Enable genuine Rectangle and Circle toolbar tools, focus/keyboard routing and tooltips. Circle-to-Rectangle must finish Circle then allow a real Rectangle drag without selecting the tool again; the reverse transition must work too. Unknown outside-window, pointer-loss and focus-loss behavior may use explicitly local cancellation with safe token cleanup, but cannot be claimed as Studio parity.

Final delivery requires real private GPUI pointer/key journeys at 1100x740 and 1400x900, normal/reverse/release-Shift/threshold/zero-axis/Escape/switch, one-step history, physical fields, defaults, shared live CLI/MCP observation, Save/New/Open/fresh-process restart, matching-state screenshots and owned cleanup. Core tests, source inspection and the independent reference are prerequisites, not native usability proof. Processing-output equivalence and physical effects remain separate open gates.
