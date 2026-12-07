# Arrange and paint order

The editor's Arrange menu offers Bring to front, Send to back, Bring forward
and Send backward. GPUI, CLI and MCP dispatch the shared `reorder_targets`
action with `targets`, `operation` and optional `expected_selection_epoch`.
The operation values are `bring_to_front`, `send_to_back`, `bring_forward` and
`send_backward`. Attached mutation guards remain required by their adapters.

## Reference behavior

The pinned Studio helpers partition selected nodes by parent. Front/back retain
relative order within selected and unselected sets. Forward/backward move each
selected run across one adjacent unselected sibling; an already trailing/leading
run stays at its edge. Selection-list order does not determine sibling order.
Selecting a group suppresses its selected descendant leaves; nodes never change
parent. Nested parents can be reordered independently in one action.

Studio builds the group tree by ascending leaf rank, inserting each group at
its first encountered descendant, then flattens the whole resulting tree.
Consequently even an edge action can normalize unrelated interleaved group
leaves. Lasercraft preserves that behavior. Local `Document.shapes` encounter
order is paint order; later leaves paint in front and win overlapping hit tests.
Studio's exported descending array order must not be mistaken for paint order.
The pinned vendor comparator and forward rendering traversal establish direction.

All shape IDs, geometry, group membership, assignments and planning keys survive.
Group member order and leaf encounter order change. Document-order processing
and equal-key planning ties consequently follow the new encounter order.

## History and admission

Changed candidates use the existing atomic controller commit, history and
prepared-job invalidation. Exact-equal candidates do not create history or
invalidate preparation; this is a deliberate local rule. Stubbed original
callbacks do not establish Studio's downstream no-op Undo behavior.

Unfinished edits, stale document/revision/selection and invalid targets retain
the shared refusals. UI selection and alignment-reference bookkeeping survive
a successful reorder. The MCP action is conservatively non-idempotent because
step operations can change order repeatedly.

## Verification

[Evidence](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/layer-ordering-20261017) records the bounded original
source execution, controller/adapter checks and private native acceptance.
Source-derived algorithm equivalence does not establish full Studio UI parity,
physical processing order or fabrication results. No device operation belongs
to this editor-only change.
