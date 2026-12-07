# UI-001 r1: Empty editor shell — structural handoff

Status: **approved for limited structural implementation**, 9 October 2026. This approval covers the empty-editor regions and observed text below. It does not approve measured pixel fidelity, control behavior, selected-object views, device protocol, or a Studio parity claim.

## Source and review

- Observation source: coordinator's `OBS-001` public-facing editor observation, transcribed in [the draft](../draft/UI-001-editor-shell.md). The coordinator reports direct interaction with installed Windows Studio; no vendor implementation source or production assets were supplied to this reviewer.
- Reviewed draft SHA-256: `af1e9c5718b5f5087dae287595f95bc2b8f3b5b095d84ca2e34a1ca42eb043bc`.
- Reference: Windows 11, xTool Studio 1.9.11, English UI; reported screenshot 1920 × 1080 including Windows taskbar, with app content approximately 1920 × 1032. Display scaling is unknown. Device plug-in 1.9.36 and firmware `40.41.018.2020.01.ht4` were separately transcribed by the coordinator.
- Reviewer: main planner/specification reviewer, `/root/astra_planner`, 9 October 2026. Review method: behavioral-text and scope review. The reviewer has not independently reproduced the UI or performed a source-image comparison.
- No screenshot, vendor icon, font, source file or other binary fixture is released with this handoff. The raw screenshot's private manifest/hash still needs to be linked before a reproducible visual-comparison claim. `OBS-001` here identifies a UI observation; it does not imply that the similarly named exploratory packet capture is sealed or accepted.

## Approved requirements

| ID | Observable empty-shell requirement | Qualification |
| --- | --- | --- |
| UI-001-01 | Dark horizontal title/tab region above the editor, with home/document-tab controls to the left and settings/support/window controls to the right | Approximate observed strip height 48 px; do not enforce exact dimensions until scale and content bounds are pinned |
| UI-001-02 | White vertical icon rail at the left, visually separated from the workspace | Approximate observed width 50 px; individual icon functions and shortcuts remain unknown |
| UI-001-03 | Light gray central surround, white gridded work area, horizontal top ruler and vertical left ruler, darker major grid divisions and a red top-left origin marker | Visible ruler labels included 0, 50, 100, 150 and onward; use independently drawn geometry/assets |
| UI-001-04 | The observed empty project shows a square work area with ruler extent 300 mm | A viewport observation only; it is not a machine travel, material or process-limit specification |
| UI-001-05 | White right sidebar, with device header above mode/material/distance controls | Approximate observed width 282 px; scale unknown |
| UI-001-06 | Observed sidebar text includes `Mode`, `Lasering on flat surface`, `Material`, `Unknown Material`, and `Distance` with `mm` units | These labels establish visible terminology only; accepted values, calculations, defaults and interactions are not specified |
| UI-001-07 | Sidebar lower area contains Preview/Framing/menu controls and, below them, a wide dark Process/menu control | Reference placement may be reproduced; unsupported actions must remain visibly unavailable and cannot emit commands |
| UI-001-08 | Canvas lower-right area contains coordinate display, undo/redo, pan and zoom controls, zoom percentage, plus an additional view control | This approves grouping/placement; unidentified control semantics and shortcut behavior remain unknown |

The reference device header displayed a model and green Ready state on restored vendor connection. An offline prototype must instead disclose its actual offline/simulator state. Matching appearance never permits a false Ready indication or enabled physical controls. This explicit truthful deviation is required and prevents a connected-state parity claim.

## Excluded behavior and unresolved evidence

The draft describes Home → New project and a Device settings modal, but this revision does not approve those workflows. Capture their full initial state, transitions and errors separately. Selection, rectangle/path gestures, tool names, tooltips, keyboard shortcuts, focus/tab order, scaling, resizing, import/export dialogs, layers, preview, connected errors and parameter behavior remain unqualified. Do not infer tool behavior from an icon or label.

Use original code and independently created icons/assets. All implemented document actions continue through the same controller used by CLI/MCP. Presentation-only state can remain GUI-local. This approval does not establish an RE-derived implementation access boundary.

## Acceptance and completion claim

Implementing these regions produces an **empty-shell structural approximation**. Record each requirement as implemented or missing. Test that unavailable process/framing/device controls cannot cause actions and the offline indication remains truthful.

Before claiming reference comparison passed, pin display scaling and exact app-content bounds, link the source screenshot/hash in the private manifest, render the same empty state at matching dimensions, and review a side-by-side/overlay with a discrepancy list. Pixel dimensions in this revision are estimates until then. Interaction and accessibility tests are later evidence, not implied by region placement.

Acceptance status at approval: limited structural specification approved; implementation comparison **not run**; Studio UI parity **not passed**; device/hardware acceptance **not applicable** to this specification. No other UI state inherits this approval.
