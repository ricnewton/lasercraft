# UI-004 r1 — limited rectangle behavior handoff

Status: approved textual behavior handoff, 9 October 2026. Based on the coordinator's direct black-box observations recorded in the [draft](../draft/UI-004-rectangle-workflow.md); the reviewer did not inspect screenshots or vendor source. [Review and limits](UI-004-review.md) are part of this approval. Images remain private and are not approved for export or production use. Implementation-agent isolation remains a separate gate.

## Reference conditions and scope

Windows Studio 1.9.11, English, guest display 1920×1080, AppliedDPI registry value 96, viewport zoom 295%. Direct per-window effective DPI remains unconfirmed. App content ends around y=1032. The connected M1 Ultra displayed Ready; no hardware operation was invoked. Positions and displayed numbers below describe this one session, not universal coordinates, device bounds or processing recommendations.

## Approved observed sequence

| Step | Action | Observed result |
| --- | --- | --- |
| 1 | Home → New project, tile near (399,472) | An empty Untitled project with a square grid. Approximate viewport origin (411,107), end (1296,993), ruler extent 300 mm. This is a viewport observation only. |
| 2 | Click rectangle rail button near (26,326) | Button highlights; no menu appears in this observed state. |
| 3 | Drag (559,255) → (854,402), then release | One selected rectangular outline spans the drag region. Corner and edge-midpoint handles appear, with a rotation handle above the top midpoint and four inset circular controls. Handle interactions are untested. |
| 4 | Inspect selection | A floating white toolbar appears approximately x578–1110/y73–133. Displayed geometry: X=50.03, Y=50.03, W=99.97, H=49.81, rotation=0°, curved-corner field=0; a lock is between W/H. Visible controls: Arrange, Align, Reflect, Edit, Offset. These additional controls are appearance observations only. |
| 5 | With the initial lock engaged, replace W with `120`, then Enter | W becomes 120, H displays 59.8; X/Y remain 50.03/50.03. This sample is consistent with proportional scaling about the top-left. |
| 6 | Click bottom Undo, tooltip `Undo Ctrl+Z` | A transient Loading indication was seen; W/H return to 99.97/49.81 and original bounds return. This approves undo of this one width edit; the keyboard shortcut and general history grouping were not tested. |
| 7 | Disengage the lock, replace W with `120`, then Enter | W becomes 120; H remains 49.81 and X/Y remain 50.03/50.03. |

The selected-object sidebar adds a Rectangle section below the existing device/material/distance controls. Visible state: Output enabled; Score selected beside Engrave/Cut; User-defined; Click to start grid test; Power (%)=1; Speed (mm/s)=20; Pass=1; Kerf offset and Defocus disabled. These are observed text and state only. This revision approves no action behind those controls and gives no safe physical processing settings.

## Acceptance and remaining uncertainty

Match the observed placement, labels, selected-state composition and tested state transitions using original implementation and assets. Keep the geometry controls in the observed floating toolbar and represent the selected-object sidebar; a permanent unrelated inspector layout does not satisfy this reference. Compare a rendered implementation under pinned reference conditions before claiming visual parity. Approval of this text is not a passed image comparison.

For the observed single-rectangle case, tests must verify that a locked width edit also updates height consistently with the reported sample, Undo restores the prior rectangle, and an unlocked width edit preserves height and X/Y. GUI, CLI and MCP must use the same underlying controller transitions. Automation may expose explicit lock/width actions without assuming it shares a running GUI session.

Displayed values are rounded observations; underlying coordinates, precision and rounding rules remain unknown. In particular, computing `49.81 × 120 / 99.97` from the displayed inputs gives about 59.79, while the observed display was 59.8. Do not derive a general rounding algorithm or exact internal geometry from these values. Preserve this uncertainty in tests and observation records; exact numeric-display fidelity needs further evidence.

Height edits, invalid input, units changes, negative or zero dimensions, other anchors, multi-selection, handle dragging, corner editing, rotation, remaining toolbar actions, redo and path workflows are outside r1. Default lock engagement is observed in this session only; persistence across documents/restarts is unknown. The transient Loading observation does not require artificial latency. Physical operations remain unavailable until separately approved; the incomplete prototype must be labelled accordingly rather than claiming full Studio parity.
