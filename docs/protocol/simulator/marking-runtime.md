# Simulator marking contract — first rectangle workflow

11 October 2026, Astra-reviewed architecture. This specifies a new independent
simulator model for offline GPUI/CLI/MCP integration. It is not a firmware wire
schema or physical coordinate qualification.
The full product target retains Circle, Polygon and Line and Studio project
persistence; this rectangle slice does not redefine completion.

## Shared flow

`Starting → Collecting → Ending → Review → Confirmed`; failures/cancellation are
terminal alternatives. Begin binds document ID/revision and current retained
owner/epoch to a fresh opaque marking ID. The source/capability is checked again
immediately before its first write. Marking is initially exclusive with upload,
frame and connected reads. An exclusive loop on that same retained instruction
owner handles heartbeats, correlated model replies and point events. On clean
End it releases the owner; ambiguous cancellation/timeout/protocol failure
retires it. No generic event bus or second instruction owner is introduced.

Wire traffic uses an explicitly simulator-only versioned contract
`lasercraft.simulator.marking.v1`, carried in the existing instruction envelope.
The request URI must visibly name the simulator model rather than pretend to be
an observed vendor route. Begin/end include marking ID; a normalized point event
includes `marking_id`, strictly increasing `sequence`, `x_mm`, `y_mm`. Model units
and datum are bed millimetres with bounds 0–300, explicitly modelled. The private
owner tuple is attached locally; an event cannot supply its own authority.

The independent out-of-band operator point-button action captures the model's
current head position only when marking is active on that instruction generation.
Ordinary position reports cannot mark points. No GUI/CLI/MCP action accepts a
point payload. Reject a stale ID, duplicate/regressing sequence, wrong envelope,
nonfinite/out-of-bounds value, inactive phase and overflowing bounded mailbox.
Do not silently drop points to keep an apparently successful draft.

Normalize valid points to the independently pinned one-decimal consumer rule
before suppressing adjacent duplicates. Rectangle has two points; later points
replace the last. Undo removes only the current draft's last point. End freezes
collection; events already emitted before End's correlated acknowledgement are
reconciled in the declared order, later events cannot change Review. Require two
points and valid finite geometry before Review/Done; define any local degeneracy
refusal explicitly rather than claim the source rejected it. End failure never
enables Done.

Done creates a material-area overlay with stable local ID, never a document Shape
or cut path. Marking and overlay revisions are separate from document revision.
Cancel with unfinished points requires explicit discard confirmation. Preview
and Delete use stable overlay IDs and expected overlay revision.

## Binding and temporary persistence

The shared SessionState owns drafts and overlays outside document JSON and
geometry Undo history. A bounded owner-to-session mailbox carries normalized
receipts; validate its source/owner/ID at consumption. Do not acquire SessionState
from an owner callback while holding the device lock. Source edits immediately
signal cancellation; polling must not be required to revoke stale first-write
permission. New/Open, device switch, connection retirement and restart clear
first-slice session areas. Save does not imply these areas were saved. UI labels
must explain temporary area behavior where that affects user decisions.

Studio customData project persistence and physical marking units/datum remain
unqualified; this temporary model is not a final substitute for that feature.
No synthetic event or request argument enables physical mutation authority.

## Backend and native proof

Use independent marking-corpus cases and separate simulator decoding/model tests,
not production-generated expected output. Backend proof is an attached CLI journey:
Begin → operator point twice → End → Done → snapshot → Delete. Separately test
MCP after schema/routing addition. Negative cases: no capability or wrong pin
causes zero writes; position reports don't mark; stale document/owner/ID/replayed
sequence refused; End failure cannot enable Done; reconnect cannot revive a draft;
End-boundary event ordering; New/Open clears overlays; document JSON/geometry
unchanged. Test both adapters, not only functions.

Then verify actual private GPUI pointer/key Mark/Rectangle/Undo/End/Done/Preview/
Delete/cancel at two sizes, field/button hit areas, focus, invalid states, resize,
scroll and persistent actions. Capture exact source/binary/scenario/profile hashes,
actions, independent simulator traces and cleanup. Relevant Rust tests, format
and strict Clippy are required. These gates do not claim physical results or
Wayland input. Consequential milestone review precedes acceptance.


The exact first model serialization is frozen in
[marking-wire-fixtures.json](../../../tests/fixtures/protocol/marking-wire-fixtures.json), MW01–MW10. Begin is
PUT `/simulator/marking/v1`, params action=begin, data schema/marking_id/shape;
End uses action=end with schema/marking_id. Replies require response type,
matching numeric transaction ID, code zero, empty message and matching schema/
marking ID/state. Point events are separate and cannot acknowledge a request.
For cancellation use the same route/action=cancel, with the schema and marking ID,
and state=cancelled on clean acknowledgement. Ambiguous cancellation retires the
connection. The production client and independent simulator must consume these
normative model cases independently, without sharing parsing or reducers.
