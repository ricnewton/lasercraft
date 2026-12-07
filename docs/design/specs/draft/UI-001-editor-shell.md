# UI-001: Studio editor shell, initial black-box observation

Status: draft pending independent review. Source: OBS-001 editor screenshot and direct interaction with installed Windows xTool Studio 1.9.11 on 9 October 2026. Viewport 1920 × 1080 including Windows taskbar; app content approximately 1920 × 1032. English UI. OS display scaling not measured. No source code or vendor assets informed this description.

## Observed structure

- Dark title/tab strip approximately 48 px tall: home control at left, active document tab with machine family and document title, tab close and add controls, settings/support/window controls at right.
- White vertical left tool rail approximately 50 px wide, separated from the workspace. Save and editing/import/tool controls use icon buttons. Exact tool names and shortcuts remain to be observed; icon appearance alone does not establish behavior.
- Light gray workspace surround occupies the center. Horizontal ruler at top and vertical ruler at left display physical coordinates; visible labels include 0, 50, 100, 150 and onward. The white work area contains a fine grid with darker major divisions. A red origin marker appears at its top-left.
- The observed empty M1 Ultra project showed a square work area with ruler extent 300 mm. This is an observed project viewport, not independently qualified travel or processing bounds.
- White right sidebar approximately 282 px wide. Device header at top shows model, a green Ready status when the existing saved device reconnects, and connection/settings/more controls.
- Below the header are Mode, Lasering on flat surface, Material, Unknown Material, and a Distance field with mm units. Units and labels are observed; parameter behavior is not yet specified.
- Bottom of sidebar: Preview, Framing and a menu control; beneath them a wide dark Process button with a menu control.
- Near the canvas bottom-right: coordinate display, undo/redo, hand/pan control, zoom decrease, zoom percentage, zoom increase, and another view control.

## Observed interactions

1. From Home, selecting New project opened an empty M1 Ultra project.
2. The saved device connection was restored and the header showed Ready. No job or motion action was selected.
3. Selecting the device settings icon opened a modal titled Device settings. Its navigation includes Basic info, Working info, Device settings, Accessory Information (truncated at the observed width), and Calibration.
4. Basic info reports module, plug-in and firmware. Scrolling reveals versions and Wi-Fi address. This observation does not authorize treating other settings controls as read-only.

## Implementation handoff

Use original drawing code, icons and assets. Reproduce measured structure and observed terminology as functionality is implemented. Do not present Ready or enabled hardware controls in an offline prototype. Record missing controls and behaviors individually rather than displaying nonfunctional controls as implemented parity.

The first layout approximation has not passed matched-size screenshot comparison. Selection, rectangle/path gestures, processing settings, tooltips, keyboard shortcuts, text, import/export dialogs, layers, preview and connected error states still need explicit reference cases.

## Acceptance for this specification

- Reproduce the major shell regions at a controlled viewport and scale.
- Compare empty, selected-object, document-open, preview and error states with pinned reference images; only empty state currently has evidence.
- Verify tab/focus order, resizing and text contrast, not merely region placement.
- Keep GUI actions on the same controller contracts as CLI/MCP. Presentation state may remain GUI-local; document mutation and device validation may not.
