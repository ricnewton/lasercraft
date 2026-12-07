# Retained SVG import hierarchy

Ordinary admitted SVG import retains nonempty `<g>` ancestry and its common root
when more than one source geometry element survives. Source groups become the
existing typed document groups, including unary ancestors supported by
[single-member groups](singleton-groups.md). The original Studio source witness
establishes the bounded no-merge grouping rule.

## Parsing and publication

The parser retains groups in source preorder and leaves in depth-first source
order. Each emitted leaf index belongs to its active group. Empty subtrees are
removed from the bottom up and remaining group references are compacted without
recursion. Source geometry count increments once for each element that emits at
least one retained geometry; supported zero-geometry elements do not affect the
count. Metadata does not create geometry or groups.

The count is deliberately separate from emitted contour count. A single source
path can generate several independent retained contours. If only one source
element survives, its source ancestors are omitted; the existing local aggregate
selection for multiple contours is retained. Studio keeps a compound source PATH
object in cases where Lasercraft uses multiple contour leaves. This representation
difference and original compound editing identity remain explicit parity gaps.

The controller calculates aggregate placement once, allocates all leaf/group IDs
with checked arithmetic, maps the complete hierarchy and validates the candidate
before one history/selection/publication. Capacity includes all retained groups,
including the SVG root. Document depth is at most 32, including that root; a
parser-admitted deeper source must fail without changing the document, selection,
history or next import placement. Shape, group, membership, XML, source-byte and
sampling budgets remain in force. Invalid input cannot publish a partial tree.

Normal selection hits the outermost imported root. Ctrl permits leaf selection;
Ungroup promotes immediate members only. Existing typed controllers provide the
same behavior to GUI, CLI and MCP. Geometry transforms, physical units, per-leaf
processing and the existing +4 mm next-import offset retain their previous rules.
Saved projects persist hierarchy; SVG drawing export still writes source vector
geometry without promising a project-group round-trip.

## Scope

Source IDs and group names are not retained as names in the current document
model. Studio automatic merge, text wrappers, nested SVG viewports, `<use>`,
stickers and unsupported paint/resource behavior are not added by this change.
The pinned witness uses supplied populated scenes, not the actual Studio DOM
parser or native renderer. Strict whole-file unsupported-feature reporting remains.

Verification must separately establish parser/controller results, real attached
adapters and actual private GPUI import, two-size typed selection, multi-level
Ungroup/history, Save and a fresh-process file load. Matching original Studio
visual/reference behavior remains an additional gate; simulator/editor passes
never establish a physical cutting result.

[Offline qualification](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/svg-ancestry-20261017/README.md) records
1,701 workspace tests, actual native and fresh-load journeys, review repair and
remaining original Studio comparison limits.
