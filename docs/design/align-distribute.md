# Align and distribute

Align and distribute work on every object kind (rectangles, ellipses, lines,
polygons, stars, paths, curves, text, text converted to paths, bitmaps) and on
groups. Each selected root moves as one object by a translation of its world
bounds, so a group keeps its arrangement and rotated objects keep their angle.
A grouped member selected on its own (deep selection) moves alone. The math is
in `lasercraft_model::alignment`; the engine applies all moves as one undo
step and leaves the selection as it was.

## Align

`align_targets {targets, mode, relative_to?}`. `mode` is `left`,
`horizontal_center`, `right`, `top`, `vertical_center`, `bottom` or `center`
(both centres, Studio's "Align center"). `relative_to` is:

- `"selection"` (default): the combined bounds of the targets. At least two
  separate objects; the outermost object on the aligned edge stays put.
- `"bed"`: the document page. One object is enough.
- `{"target": <one of the targets>}`: a key object, which stays put.

Moves smaller than 1e-9 mm count as already aligned, so repeating an alignment
changes nothing and records no history. Bed edges are inset by the same amount
so rounding cannot push an object just off the bed.

## Distribute

`distribute_targets {targets, axis, spacing?}` needs at least three separate
objects. `axis` is `horizontal` or `vertical`. `spacing` is `gaps` (default,
Studio's distribute: equal gaps between neighbouring edges, keeping the overall
span) or `centers` (equal distances between centres, keeping the first and last
centre). Objects keep their order along the axis; ties keep selection order.
Overlapping objects can give negative gaps, so repeating `gaps` may move them
again.

## Place on the bed

`align_targets` with `relative_to: "bed_as_one"` moves the whole selection as
one block, unlike `"bed"`, which moves each object; with `mode: "center"` it
centres the selection on the bed keeping its size. `fit_targets_to_bed
{targets}` scales the selection uniformly to the largest size that fits the bed
(no margin; Studio's adaptive fit documents none) and centres it. A line fits
by its length. Repeating either changes nothing. The CLI has `object fit`.

All three commands take the usual optional `expected_selection_epoch` and live
document/revision guards. The CLI has `object align` and `object distribute`.

## In the app

The selection toolbar's **Align ▾** menu follows Studio's Arrange items and
shortcuts: Align left (Ctrl+Shift+L), Align horizontal centers (Ctrl+Shift+E),
Align right (Ctrl+Shift+R), Align top (Ctrl+Shift+Alt+T), Align vertical
centers (Ctrl+Shift+M), Align bottom (Ctrl+Shift+B), Align centers
(Ctrl+Shift+Alt+M), Distribute horizontally (Ctrl+Shift+H) and vertically
(Ctrl+Shift+V), plus Distribute horizontal/vertical centers. With one object
selected, alignment is to the bed, as in Studio. The last entry, "Align to:
each other / bed", switches multi-object alignment to the bed. Below the
distribute entries, **Center on bed** and **Fit to bed** run them.

## Moving the view

The Pan (hand) button at the bottom right of the canvas turns on the hand tool:
a left drag anywhere on the canvas moves the view and never selects or edits.
Escape or choosing a drawing tool turns it off. A middle-button drag pans with
any tool, and the scroll wheel pans (Ctrl zooms). Clicking the zoom percentage
fits the view; the mm/in button switches units.

The Studio source witness for group alignment is recorded in
target-alignment-source.
