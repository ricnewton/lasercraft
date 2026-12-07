# Explicit stable processing order

The default preparation order remains document encounter order. An optional
`stable_layer_priority` policy sorts supported outlines by signed layer, then
signed priority, retaining encounter order for equal keys. This is a bounded
ordering option, not a nearest-path optimizer or full Studio planner replacement.

Projects store `processing_ordering` and
`planning_assignments`. Each assignment identifies a leaf by `shape_id` and
contains explicit signed 32-bit `layer_id` and `priority_id`. Missing keys are distinct from
zero. Partial assignments may be saved, but stable preparation requires keys for
every processed leaf and currently accepts only straight Rectangle/Path Score
and Cut operations. Default preparation retains its broader existing admission.

UI, CLI and MCP use the same guarded controller actions to assign keys and
choose the policy. Assignment expands group targets atomically, supports undo
and redo, copies existing keys when duplicating and removes them when deleting.
Invalid keys, stale source guards and pending edits refuse without partial
changes. A planning edit invalidates an earlier preview or prepared candidate.

Preparation first binds compiled bodies to their source objects, then sorts the
completed objects. It preserves each object's settings and contiguous passes.
The immutable preparation summary exposes the chosen policy and actual
`ordered_object_ids`; consumers do not infer ordering from unrelated metadata.
The historical score-only diagnostic remains separately in document order.

The regression fixture uses four distinct bodies and deliberately scrambled
assignment metadata, signed keys, equal-key ties and reversed encounter order.
A retained CLI golden proves unchanged default program bytes after
conversion, keys-only changes and switching back to document order. Candidate and
archive checks bind the grouped program to the current document revision.
Native acceptance now covers explicit key drafts/Apply, pending Save refusal,
two window sizes and locally prepared ordering. Real CLI/MCP journeys cover
output preservation and shared save/reopen; attached stale requests refuse.
See the [native receipt](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/studio-discovery/stable-grouping-native-20261011/README.md)
for the precise proof and chooser limits. Physical qualification remains separate.
