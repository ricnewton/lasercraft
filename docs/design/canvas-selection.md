# Canvas selection

The Select tool supports the offcut workflow: ungroup imported artwork, select
several paths, Group, then move the selection together.

- Click artwork to select its outermost group or standalone shape. Clicking an
  already selected member preserves a multiple selection for dragging. Pressing
  unselected artwork and dragging selects and moves it in the same gesture.
- Ctrl/Cmd-click or Shift-click toggles a root. Alt-click selects a leaf inside
  a group; combine Alt with a toggle modifier to select several leaves.
- Drag empty canvas to select fully enclosed visible roots, in either direction.
  Ctrl/Cmd/Shift-drag adds enclosed roots. A partially enclosed group stays out;
  a group with hidden members stays out. Selection does not alter geometry.
- Drag inside a marked material area also selects artwork. A simple click still
  selects the marked area. These are distinct selections.
- Escape cancels a rectangle without changing the previous selection, including
  while a modifier remains held. View, document, sheet or focus changes cancel
  pending selection gestures. Undo/Redo waits for gesture completion/cancellation.
- Plain drag anywhere inside the highlighted selection box moves the selection,
  including empty space between group members. Modifier selection and visible
  resize handles retain priority. Resize only through visible eight-pixel handles;
  midpoint handles are omitted when crowded. Shift keeps the aspect ratio, Alt
  resizes from the centre, and the handle above the box rotates (Shift: 15° steps).
  Zero-area paths have no resize handles. Stroke hits take priority over another
  shape's enclosing interior, helping select nested cut paths.
- The canvas draws each object in its operation's colour: Engrave dark grey
  (#1F2329), Score green (#12A150), Cut red (#E5322D); selected objects draw in
  the selection blue (#2F91FF). Studio colours objects only by layer tag, so
  these colours are Lasercraft's own (`VectorOperation::canvas_colour`).

The transient rectangle stores its source selection epoch, document revision and
viewport. Mouse-up dispatches `select_targets` through the existing guarded native
session route. Additive selection merges the source selection then uses guarded
Replace; it is not a new controller action. Group/Ungroup/translation remain shared
controller operations available to native, CLI and MCP adapters.

Verification: [25 October 2026](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/canvas-selection-20261025/README.md).

## Pointer ownership and brief session contention

Selection-and-drag retains the original pointer-down until that exact selection
reply and authoritative snapshot are accepted. It records mouse-up while waiting,
ignores movement after release, and retires the old continuation on a new press,
Escape, focus/view/source changes, refusal or retry expiry. It never infers
acceptance merely because selection targets happen to match.

Move/resize release uses the existing bounded not-admitted Busy retry path with
original document revision, selection epoch and targets. It does not discard a
completed drag merely because another session read briefly holds the lock. A
stale source refuses the original edit instead of retargeting it.

[Follow-up verification](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/canvas-selection-20261025/drag-followup/README.md).
