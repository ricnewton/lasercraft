# Canvas gesture contract

GPUI keeps `Studio.canvas_gesture` as a local draft with the observed document ID,
revision, selection epoch and explicit targets, pointer-down layout and original
aggregate bounds. Pointer moves only change preview geometry. Release dispatches
one `translate_targets`, `resize_targets` or `rotate_targets` through the
live session, so each drag is one undo step. A resize sends the dragged sides'
`width` and/or `height`, `lock_aspect` and the `anchor` that stays put (the
opposite handle, or `center` with Alt) with `expected_selection_epoch`; document
ID/revision remain request guards. Controller validation, document persistence,
group membership and undo apply identically to native, CLI (`object resize`) and
MCP adapters.

Eight aggregate handles resize about the opposite edge/corner, or about the
centre with Alt. Shift keeps the aspect ratio; with the ratio lock on, or for a
text-only selection (its font size follows a uniform scale), handles keep it
without Shift and Shift frees it. A proportional corner follows the axis that
grew more relatively (Studio, UI-006); a proportional side scales the other axis
about its centre. Crossing the opposite edge clamps to a positive minimum; this
does not introduce reflection. The round handle above the top centre rotates
about the selection centre, clockwise as dragged; Shift lands the angle on 15°
steps. The geometry fields read out the dragged box and angle live. The math is
`lasercraft_model::handles`. Flat aggregate geometry retains move
but refuses bounds resize. Escape, focus loss, changed selection/document/view,
or unavailable commit cancels the draft. Preview never authorizes device work.

Per-tab viewport state remains `zoom: u16`, `pan_x: i32`, `pan_y: i32`. Tab switches
must cancel or block `canvas_gesture` and the existing DrawingUi drafts, and clear
`drawing_layout` so the next render creates a fresh coordinate frame. Plain wheel
pans; Ctrl+wheel changes zoom while retaining the pointer's document coordinate,
within integer-pan rounding. Navigation cancels active pointer drafts.

These are implementation and regression contracts. Native pointer acceptance
and matching Studio evidence are separate coordinator-owned checks.
