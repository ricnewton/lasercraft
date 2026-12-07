# Native processing clipboard acceptance

This executable-test contract supplements the shared-state semantics in
[processing clipboard](../../processing-clipboard.md). It preserves the
17 October Python journey's coverage during migration to Rust. The input files
are explicitly synthetic; opening them does not prove native artwork creation.
Their retained version19 bytes stay unchanged. Current Open expectations declare
the version19→20 migration explicitly; all other fields must remain identical.
Expected documents must not be produced by the application's loader.

| Requirement | Observable native acceptance |
| --- | --- |
| PC-01 | Fresh process has an empty buffer. Edit and artwork context menus show Copy settings enabled for the supported source and Paste settings disabled. Qualify both 1100×740 and1400×900 views. |
| PC-02 | Ctrl+Alt+C/V while the Power input owns focus leave the buffer generation, session metadata and complete document unchanged. |
| PC-03 | Shortcut Copy increases generation exactly once without changing session metadata or document. Real CLI and MCP agree on buffer status and document. |
| PC-04 | Shortcut Paste changes only the target's active mode, copied whole Score profile and Output flag. Exact whole-document comparison preserves inactive profiles, other leaves, geometry, groups and context. One revision and one Undo/Redo restore the expected documents and selected leaf. |
| PC-05 | Equal-value Paste still creates a distinct history entry. Undo it, then undo the preceding effective Paste; the first leaves document bytes equal, the second restores the pre-paste document. |
| PC-06 | Exercise Edit Copy, context Paste, context Copy and Edit Paste via freshly observed captions. Opening a context menu must preserve the selected leaf. Check enabled presentation before activation. |
| PC-07 | At both viewports, native leaf hits select exactly the intended leaf, and menu captions remain visible. An inherited coordinate map alone is insufficient evidence. |
| PC-08 | Native Save As writes the exact edited source document. Native Open of the destination changes document identity and preserves buffer status. Cross-document Paste/Undo/Redo matches the independent expected document and history. |
| PC-09 | Native Save As writes the exact pasted destination document and clears dirty state at the expected path. |
| PC-10 | A separate fresh application process opens that actual saved file, restores every document field, and starts with an empty buffer and visibly disabled Paste at both viewports. Same-process Open cannot prove this requirement. |
| PC-11 | A subsequent native Process journey explicitly turns copied Output on and checks the simulator's received archive against the independent Score rectangle oracle, then observes task-bound completion. Editing-only acceptance cannot satisfy this row. |

PC-11 starts from the actual native-saved destination, hash checked before Open.
The native Output toggle must produce exactly one document revision and change
only the copied leaf's Output-off flag. Distance10 and optional offline lab setup
must not rewrite its Score3%/20mm/s/two-pass profile, inactive modes or geometry.
Exercise the disconnected Process/path-review entry, native connection profile
Load/Configure/Connect in Details, explicit Plastic category and signed zero
offsets, then a fresh connected path review and native upload Start. These are
simulator lab choices, not inferred physical setup or an official material recipe.

After prepared acknowledgement, validate the actual simulator-received ZIP with
the independent clipboard oracle and all16 corruption checks. Observe a bounded
prepared interval without execution before pressing the simulator operator Start.
Working and finished states must retain the app's attempt/connection epoch and
the simulator's task identity; task retirement may clear the later simulator
query ID but must never substitute another nonempty ID. CLI/MCP independently
observe settled status and the exact authored document. Preserve archive hashes
through completion. No new physical timing, fabrication or Studio capture claim
follows from this simulated sequence.

All application mutations use pointer/keyboard events; attached adapters observe.
Use a private X11 display, isolated HOME/runtime and loopback-only simulator.
Record fixture, application, driver and adapter hashes, actions, viewports,
failures and cleanup. Qualify caption/presentation observers with actual positive
and negative frames before counting a journey as passed. A measurement-only run
does not prove Copy/Paste. Product-core tests remain necessary for unsupported,
partial, stale, generation and provenance cases beyond this native fixture.

Historical evidence is retained in
[editing/persistence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/processing-clipboard-20261017/README.md)
and [Process](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/processing-clipboard-process-20261017/README.md).
The Rust [archive checker](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/clipboard-transfer-rust-20261018/README.md)
replays received bytes; that replay does not renew the historical UI qualification.
The [Rust native replacement](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/processing-clipboard-rust-20261018/README.md)
qualifies PC-01 through PC-10 on the recorded current GPUI build.
[Rust native Process](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/clipboard-process-rust-20261018/README.md)
qualifies PC-11 using the actual version20 saved project, independent received
archive and task-bound simulator completion. The wider unsupported and original
comparison gaps in the shared-state contract remain open.
