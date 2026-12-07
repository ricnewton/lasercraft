# Single-member groups

Studio's ordinary multi-leaf SVG import can retain source ancestors with a
single member. The original-source witness
establishes this import behavior. Documents permit those nonempty groups
without adding provenance flags or changing ShapeGroup's fields.

## Persistence and compatibility

Groups have one or more members. Empty groups, duplicate/zero IDs, missing
children, duplicate parents, cycles, unordered children and resource-limit
violations are rejected. Group IDs retain their distinct namespace from shape IDs.

Copy/paste duplicates the entire selected ancestry and remaps both namespaces.
Clipboard fragments intentionally accept only the current artwork version, as
do project files; older files are refused rather than migrated. The MCP load
schema advertises minItems=1.

## Editing behavior

The ordinary Group command still requires at least two normalized targets.
Ungroup explicitly removes a selected group, including a unary group, and
promotes its immediate members. Undo/Redo restores the exact preceding hierarchy
and selection through the shared controller.

Deletion and reparenting compare cleanup candidates with the document before the
edit. Empty groups are always removed. An ID that already had exactly one member
before the edit survives while nonempty. A group newly reduced from multiple
members to one is promoted away, retaining the established editing policy.
Cleanup repeats through ancestors; unrelated unary groups must not disappear.
Duplication and clipboard retain unary groups without cleanup or flattening.

This is an explicit local editing policy, not a claim that Studio uses identical
post-import deletion/reparenting rules. It permits faithful import hierarchy
without inventing durable imported-provenance semantics.

## Scope and next dependency

The schema/controller prerequisite does not itself change SVG import, which still
creates a flat aggregate group. The next slice must retain source ancestry and
separate original SVG element counts from generated contour counts, preserve
aggregate placement and history, then prove actual GPUI import/Ungroup/selection/
fresh-process persistence and matching-state Studio comparison. Existing group
alignment and processing operate on resolved leaves; no device operation is
needed to qualify this editor change.

[Software verification](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/singleton-groups-20261017/README.md) records
the workspace and final focused results, exact v18 migration and remaining UI/import limits.
