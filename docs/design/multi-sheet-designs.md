# Sheets within a design

Decision started 24 October 2026. Implemented and verified 25 October 2026.
Native acceptance combines successful editing/save stages and fresh native Open
continuations at1100×740 and1400×900; see [verification](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/multi-sheet-native-20261025/README.md).

## User outcome

Keep the parts for one box in one saved design, arranged over several physical
sheets. Switch between those sheets without opening separate files. The owner
confirmed that sheets may use different materials and processing settings;
new sheets start with a copy of the current sheet's settings.

Existing top-level project tabs continue to represent separate files. Add an
inner sheet strip immediately above the canvas, with the active name and a
visible **+**. Use **Sheet** in product language to distinguish this from files
and from the small retaining tabs used in laser cutting.

## Interaction contract

- A design always contains at least one sheet. Old designs open as Sheet 1.
- Click a tab to switch. Retain each sheet's artwork, selection and view.
  Material and object processing settings belong to that sheet.
- Add creates a blank sheet and selects it. Copy material/settings by value;
  later changes do not update other sheets. Duplicate also copies artwork.
- Double-click a name or use its menu to rename. Reject blank/overlong names
  in place; keep the draft for correction. Escape cancels without mutation.
- Offer Duplicate, Move left/right, and Delete through the tab menu. Pointer
  reordering can supplement the accessible move actions. Right-click opens a
  compact context menu at the pointer; Shift+F10 anchors it below the focused tab.
  Arrow keys skip disabled items, Enter activates, and Escape/Tab or an outside
  click dismisses it. Rename and populated-sheet deletion remain dialogs; the
  context menu has no backdrop dimming or Cancel button.
- Confirm deletion of a populated sheet and provide recovery; last-sheet
  deletion is unavailable. Sheet structure recovery must not misleadingly
  share a label with artwork-only Undo.
- Overflow scrolls horizontally, keeps the active tab visible and preserves
  Add. A Sheets overview provides names and thumbnails for larger designs.
- **Process** remains the ordinary primary action. Its preview prominently
  names the selected sheet. Only that sheet contributes output. Returning
  from preview preserves sheet contents and selection.
- Save and Save As save the entire design atomically. Dirty state covers all
  sheets; a save must never silently discard an inactive sheet.

Artwork undo remains scoped to the active sheet. Project renaming retains its
existing undo behavior through a separate project-name history, ordered against
the active sheet's edits. Restoring artwork must never restore a stale project
name from an older snapshot. Deleted sheets have an explicit **Restore deleted
sheet** action; recovery restores their content, settings and editor history.
This avoids making ordinary artwork Undo navigate to an unrelated sheet.

Example: **Box body** (3 mm birch), **Lid** (3 mm acrylic), **Dividers**
(3 mm birch). Selecting Lid changes the canvas, objects and material inspector
together. Processing Lid cannot include the body or dividers.

## Physical setup and asynchronous work

Changing a sheet does not establish that the corresponding material is on the
machine. Do not carry measured Distance, captured placement authority, prepared
jobs or framing approval to another sheet, including when returning to a
previous sheet. Retain passive design settings separately from physical facts.
Preserve existing guarded measurement/setup workflow.

Refuse sheet changes during unfinished edits and unresolved preparation or
device operations using the shared controller/session guards. Every activation
advances the live revision; A → B → A must not admit an old request for A.
Delayed imports, measurements and previews cannot mutate a newly active sheet.

## Storage and adapters

Keep the current flat Document as a single-sheet payload. Add a versioned
project aggregate with stable sheet IDs, ordered sheets and active sheet ID.
Keep file identity, name/path and saved baseline at project scope. Separate
sheet editor state from application resources and device/session authority.
Persist a processing-default template for each sheet as well as its object
bindings, so a blank sheet retains copied defaults across save and reopen.

Reuse the bounded archive/resource machinery. Validate count, IDs, active ID,
names, all documents and aggregate resource budgets before replacing live
state. A single-document JSON/archive opens as Sheet 1.
Explicitly distinguish active-sheet interchange export from full-project save.

GUI, CLI and MCP must use the same sheet operations and live state. Include
list/add/switch/rename/duplicate/reorder/delete, with document/revision guards.
Do not implement sheets only in the native widget or reuse independent-file
tabs under a different label.

Shared actions are `list_sheets`, `add_sheet`, `switch_sheet`, `rename_sheet`,
`duplicate_sheet`, `move_sheet`, `delete_sheet` and `recover_deleted_sheet`.
Mutations in a live session require its current document ID and revision.
Sheet IDs are stable nonzero integers; move uses a zero-based destination index.
The CLI exposes these under `sheet list/add/switch/rename/duplicate/move/delete/restore`;
commands needing arguments take the same JSON object as MCP. For example,
`sheet rename '{"sheet_id":2,"name":"Lid"}'`. Live session metadata includes
`active_sheet_id`, while `document_id` continues to identify the whole design.

One confirmed set of marked regions belongs to the design's physical bed and is
shown on every sheet. Sheet activation preserves its region IDs and geometry.
Workspace restart restores one whole-design-bound passive snapshot with new
region IDs; historical per-sheet snapshots are not merged, and recovery never
restores physical authority. The existing workspace limit of 64 saved region sets
and 2 MiB metadata remains global across all projects.

Distance is separate session state: reuse across sheets requires the same
material identity, thickness and software target with unchanged observed device
setup. Unknown materials do not share Distance across sheets; connection/setup
changes and new/replaced projects clear cached reuse. See the current
[mark-area contract](mark-area.md), REL-010, and
`session::sheets::tests::saved_workspace_regions_are_design_global_after_restart`
for the design-global geometry boundary. Sheet artwork, material settings and
history remain independent.

## Acceptance

Exercise real GPUI input at 1100 × 740 and a larger viewport on the private
display: create and edit two sheets, switch and rename them, recover an invalid
name and deletion, overflow, keyboard focus, save and restart. Prove each
sheet's material and history remain independent. Test CLI and MCP separately,
including attached live-state agreement and A → B → A stale requests.

Use distinct geometry on each sheet to prove that Process prepares only the
active sheet. Test single-document opening, malformed aggregate rejection without
mutation, raster assets, whole-project dirty state and aggregate limits.
Rust changes require relevant tests, formatting and strict Clippy. A browser
prototype is design evidence only, never native GPUI acceptance.

## Reference decisions

[LightBurn Pages](https://docs.lightburnsoftware.com/2.2/Reference/Pages/)
documents per-page artwork with shared cut settings. Borrow discoverable page
navigation; deliberately use independent sheet settings as requested here.
[xTool canvases](https://support.xtool.com/article/3451) documents a thumbnail
panel and canvas management. Borrow the overview for larger projects.

The inspected [Rows screen](https://mobbin.com/screens/36029277-b374-4662-9b4c-b292e8f0adb0)
shows a compact inner page tab and Add next to the working surface. The inspected
[Framer screen](https://mobbin.com/screens/4c4b8c18-75a5-481e-85c7-10588ad0df17)
separates page navigation from layers. These are rendered stills, not observed
interaction sequences; keyboard, recovery and persistence above are our design.

Nesting is a later independent capability: preview layouts, respect grain,
spacing and margins, create overflow sheets, report unfitted parts and apply
as a recoverable transaction. No optimality guarantee and no automatic cutting.

### Overflow navigation — 25 October 2026

The sheet strip has compact left/right chevrons beside the persistent Sheets
control. Each activation scrolls roughly four-fifths of the visible strip and
clamps at either end. The arrows retain a fixed footprint to avoid layout
oscillation; unavailable directions are muted and skipped in Tab traversal.
Enabled arrows support pointer and keyboard activation and hover hints.
Scrolling changes only the viewport, never the selected sheet or document.
Horizontal wheel scrolling and sheet-key navigation remain available.
