# Processing a vector selection

The editor supports Score/Cut settings on a selected vector leaf, imported SVG
group, nested group or multiple vector targets. UI, CLI and MCP use the existing
`set_targets_processing_mode`, `set_targets_process_settings` and the sparse
`patch_targets_process_settings` controllers. The full-tuple setter stays available
for callers explicitly replacing every value.
The native session admits these actions through its nonblocking document-edit
route, with the same document, revision and selection-epoch checks as other edits.

## Inspector behavior

Aggregate only each leaf's active profile. Different inactive Cut/Score profiles
do not make otherwise common active settings mixed. A common mode is highlighted;
heterogeneous Score/Cut modes leave both choices available. Changing the mode
activates each leaf's own retained profile rather than copying another leaf.

Common power, speed and pass values remain visible. A differing field shows
`Mixed`, with no hidden first-leaf value. Editing one field applies only that
field to every selected leaf, preserving each leaf's other values. Untouched mixed
blanks are omitted. An edited field cleared to blank is invalid; Escape restores
accepted values. Enter/blur and slider/pass controls share the same guarded patch
route, with no duplicate commit from Enter followed by blur.

This supersedes the earlier local full-tuple policy. The independently executed
[original field chain](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/processing-field-source-20261017/README.md)
shows a Power-only edit of1/20/1 and2/30/2 becoming3/20/1 and3/30/2. It qualifies
ordinary field emission and per-object merging under disclosed collaborators,
not the original app's full Vue/history behavior or all custom widgets.

One Apply updates all normalized target leaves in one history entry, preserving
geometry, group topology, inactive settings and objects outside the selection.
Drafts bind the complete observed selection, including epoch, document/revision,
generation and mode. Selection ABA or a pending selection/history/transform cannot
retarget an old draft. Singleton Fill/bitmap behavior remains supported; grouped
Engrave is explicitly unavailable until the shared backend supports it.

## Verification boundary

Controller/session and inspector regression checks establish edit semantics and
guards. Delivery additionally requires actual private GPUI import, group mode and
numeric edits, invalid-input recovery, Undo/Redo, save/reload and a joined Process
journey against the independent standalone simulator. CLI/MCP adapter mutations
and matching-state Studio comparison are separate evidence. Simulated execution
does not establish physical cutting results.

Reference: UI-013 and
processing-settings analysis.

## Sparse patch admission and completion contract

`ProcessSettingsPatch` contains optional power_percent, speed_mm_s and passes.
Omitted fields preserve per-leaf values; empty, explicit null, unknown or invalid
fields refuse. All actual active operations must match the explicit requested
Score/Cut mode; Fill, mixed modes and nonvector targets refuse atomically. Never
switch active modes implicitly. Validate every merged profile before publication.
Effective no-ops retain provenance and create no revision/history entry.

Draft membership comes from differences against captured originals; parse only
changed fields. Retain document/revision, selection epoch, generation and mode
guards through blur. Returning text to its original value removes that patch field.
A successful patch refreshes aggregation, leaving unrelated mixed values blank.
Invalid edits stay local and block Process/mode changes until reset or corrected.

Implementation acceptance requires partial Power/Speed/Pass and two-field cases,
untouched inactive settings/provenance, no-op and late-target/Fill/mode/stale/null
refusals, one Undo/Redo and persistence, actual native SessionHandle admission and
real CLI/MCP adapters. Native mixed-group proof must include Enter, blur, invalid
blank/Escape, slider/pass, stable rows and preserved distinct output settings.
Do not reuse the historical full-tuple native result as this new behavior's proof.
Original ramp_min_power side effects remain outside the current retained model.
Source witness and sparse core/UI/CLI/MCP implementation are delivered. Native
editor acceptance is recorded in [sparse edits](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/processing-patch-20261017/README.md).
Mixed-profile native Process and independent received-output qualification now
pass in [the joined journey](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/mixed-processing-process-20261017/README.md).
Sparse native Save/reopen now passes in [fresh-process persistence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/sparse-settings-persistence-20261017/README.md).
Matching original Studio gestures remain separately unqualified.
