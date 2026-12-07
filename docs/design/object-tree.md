# Objects tree

The Objects panel displays the retained hierarchy in document encounter order,
including interleaved root shapes and groups. Names are optional document metadata
keyed by typed shape/group identity. Duplicate display names are allowed; IDs are
never changed by renaming. Names are trimmed, single-line, 1–128 characters and
at most 512 UTF-8 bytes. Empty edits are rejected with the draft retained.
Names are stored in the document's optional `object_names` list.

Rows are single-line with disclosure, name, operation initial (E/C/S), and canvas
visibility. Indentation continues through deep hierarchies. F2/double-click opens a compact rename popover,
Enter accepts, Escape cancels. Up/Down/Home/End navigate visible rows; Left/Right
collapse/expand or navigate parents/children. Right-click has Rename, Move up/down,
Move into group, Move out of group and Delete. Into-group also offers Sheet root.
Move out inserts immediately after the former parent. This iteration uses explicit
commands; drag-and-drop is deferred.

Moves use stable parent/before anchors through the shared controller and preserve
geometry, processing/material settings, leaf Output, names and session visibility.
They keep nonempty singleton groups and remove empty ancestors. Group Output and
visibility aggregate leaves; new entrants do not inherit a group's apparent state.
Names survive duplication/clipboard ID remapping; deletion and ungrouping prune
orphaned names. Undo/redo includes retained document edits. As before, restoring a
deleted object through Undo does not restore its former session-only hidden state.

Native drafts capture document, sheet, revision and selection epoch. Stale/busy
edits are refused without retargeting. Renaming blocks conflicting file/editor
actions. Clicking outside the rename popover cancels the draft. Menu navigation reveals the
focused destination. GUI, CLI and MCP dispatch the same rename/move operations.

Design references inspected through Mobbin on 25 October 2026:
[Framer layers](https://mobbin.com/screens/998d4d23-8eb3-41f6-aced-16b458da1b82),
[MagicPath hierarchy](https://mobbin.com/screens/60b61239-666a-4e53-9799-3191bc660904),
[Wix layers](https://mobbin.com/screens/60d1b53e-c636-4af6-95af-ce4a20897f5c).
The common pattern is compact rows, disclosure arrows and restrained selection.
These are interaction references, not claims of application parity.

Large projects also exposed repeated full-design validation during status reads.
Controller dirty comparison now serializes its already-validated retained state
once; there is no cache. Loading, mutation/history admission, public Design
validation and file encoding retain their full checks. Byte-equality tests compare
this path with validated archive metadata through edits, sheet navigation and
undo/redo. On the included example, 20 reads measured about 750 ms before and
182 ms after in the debug build; this is a local measurement, not a general UI
latency guarantee. Rename/move use the existing bounded selection retry for a
not-admitted busy lock; stale requests and terminal refusals are never replayed.

Before a full box cut, prioritise a measured thickness/fit coupon and a supported
joint/kerf workflow. The current box template explicitly uses nominal 3 mm butt
joints and a loose lid; the editor's kerf control remains unavailable. Review
inner-before-outer cutting, coincident edges, margins/grain and per-sheet materials
and settings through Process. The organiser fixture demonstrates document editing;
it is not evidence of a dimensionally fitted or physically tested box.
