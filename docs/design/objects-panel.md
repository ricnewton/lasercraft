# Objects panel and separate canvas visibility

21 October 2026. The first native implementation follows the owner's grouped
Cut/Engrave inspection workflow. It is an implemented product workflow, not a
claim of exact Studio panel parity. Native acceptance is still required.

Objects opens a collapsible 200-pixel overlay next to the tool rail. The tree
preserves document groups and derived shape-kind/ID names. All, Engrave, Cut and
Score shortcuts select matching leaves without ungrouping. The right inspector
shows operation counts for mixed selections rather than empty disabled settings.
Homogeneous vector Engrave selections share Power, Speed, Pass and Lines per cm
inputs. Mixed values show Mixed; only edited fields change on each leaf, in one
undoable transaction, preserving each leaf's other retained settings and
inactive profiles. This does not convert active operations.

Hide/Show controls affect canvas paint and hit testing independently from
Output. A mixed group Hide hides all descendants; Show restores all when all
are hidden. Hide selected and Show selected apply to the selected subset. Hidden
objects remain accessible in the tree and retain selection; whole-group
transforms still include hidden members. The inspector explains hidden
selection. Processing and preview continue to use Output, including hidden
objects. Canvas visibility is explicitly session view state: it is excluded
from project bytes and artwork Undo/Redo, and new/open documents show all.

The shared `vector_state` includes `hidden_shape_ids` and `canvas_view_revision`.
`set_canvas_visibility` takes targets, visible and expected_view_revision.
`patch_targets_fill_settings` takes targets, expected_selection_epoch and a
sparse patch of power_percent, speed_mm_s, passes and density_lines_per_cm.
Present null, unknown fields, empty patches, invalid values, stale selections
and mixed active operations refuse. Both actions use ordinary document/revision
guards and the native nonblocking SessionHandle path, CLI and MCP dispatch.
Visibility does not change saved bytes, Output or processing authority.

The editor now paints active Fill outlines as filled retained geometry. This is
an editing representation, not compiler qualification. Curved Fill compilation
and jobs containing multiple outputs with Fill remain outside this increment;
existing Process capability refusals remain unchanged. Panel visibility does not change canvas extent, zoom, pan or artwork placement.
Actual hit origins remain measured from the native bed rendering callback.

Verification: [native evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/objects-panel-20261021/README.md)
records actual pointer/keyboard subset editing, Hide/Show, Undo and two viewport
sizes; shared core, native routing, CLI/MCP, formatting and strict Clippy pass.
Visibility suppresses selection resize handles when any selected member is hidden.
Per-row keyboard traversal, long-list scrolling and exact Studio comparison remain
outside this initial acceptance run.

## Group navigation — 23 October 2026

The Objects tree opens by default. The inspector retains a clickable path from
All objects through each shared ancestor group, even while editing one leaf or
one operation. Whole group selects the nearest containing group as an actual
group target; it does not merely select its leaves. Clicking an earlier ancestor
selects that outer group. For selections spanning unrelated roots, All objects
selects the document roots while preserving group identity.

Inspector Engrave/Cut/Score shortcuts are scoped to that nearest common group.
The tree's top shortcuts remain document-wide. A selection inside a nested group
therefore exposes that group's operations; the ancestor path is the explicit
route to the outer composition. Show objects opens the tree and expands the
selected targets' shared ancestors. Navigation uses existing guarded selection
controllers and does not mutate grouping, settings, Output or artwork history.

Decision: keep actual object hierarchy separate from operation shortcuts, rather
than inventing Cut/Engrave groups. The supplied screenshot shows that replacing
the mixed inspector with leaf settings removed the user's route back. Persistent
ancestry and a visible tree address that specific recovery problem. This change
does not introduce canvas isolation mode or new double-click/Escape behaviour.

Reference: xTool's maintained [grouping guide](https://support.xtool.com/article/2545)
describes nested groups, double-click entry, Escape exit and one-level Ungroup;
its [object list guide](https://support.xtool.com/article/2532) describes group-row
selection and show/hide. These are documentation evidence, not newly observed
interaction. Pinned Studio 1.9.11 / M1 Ultra extension 1.9.36 observations in
`lasercraft-research:notes/docs/research/UI-017-composition-observation.md` independently establish nesting,
one-level Ungroup and nonmutating Ctrl deep-selection. Our ancestry buttons are
an intentional UX extension, not a claim of exact Studio layout parity.


## Tree gestures and floating panel — 23 October 2026

The panel covers the left edge of the canvas without changing its layout. It
paints after the canvas in the normal editor body, before root menus and modal
overlays. Occlusion and event propagation keep panel clicks/scrolling from
reaching artwork underneath. Collapse/reopen must preserve artwork pixel
positions at a fixed viewport.

Plain row click replaces selection. Ctrl-click (Command-click where applicable)
adds/removes the row's objects. Removing a child from a selected group produces
a leaf selection excluding that child, without changing the group. Shift-click
selects the contiguous visible row range from the last plain/control click;
Ctrl+Shift adds that range. Collapsed descendants are not separate range rows,
but selecting a group row still includes its descendants. An unavailable or
other-document anchor falls back to the clicked row. All results go through the
existing guarded shared selection controller.

File contains project creation/open/save, Recents and SVG export. Import image
and Templates remain available from the left toolbar. SVG pixel conversion is
labelled SVG import scale: 72/96 px/in under Settings; it changes conversion of
pixel-sized artwork on future imports, not processing settings or existing art.

Recents records up to ten successfully opened/saved GUI project paths, newest
first, using an atomic SQLite transaction independent of document bytes. Paths
are canonicalized/deduplicated; failed project actions do not update history.
Startup restores the list, and background file work updates it without blocking
the GUI. Rows show the filename and parent directory. The submenu supports
pointer and arrow/Enter navigation; selecting a path uses the ordinary guarded
Open flow, including busy/dirty-document handling. Missing paths remain in the
list and surface the ordinary open error. Existing files are not scanned to
populate history; history begins with successful opens/saves in this version.
