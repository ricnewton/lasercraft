# Mark Area continuous capture contract

> Updated 25 October 2026: the [current Mark area contract](mark-area.md#continuous-capture)
> supersedes this document's too-few-point clearing and empty Done semantics.
> Incomplete End retains points; Done needs a completed finite region and cannot
> publish an empty replacement. Sequence/owner/barrier rules below still apply.


17 October 2026. Status: source-backed implementation present; offline acceptance is being qualified.
Full goal remains active. The earlier capture-guide delivery fca9879f remains valid
only for its recorded workflow; it is not proof of continuous capture.

Source: findings and
[reproduced oracle](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/mark-area-continuity-source-20261017).

## Required behavior

Reproduce the pinned Studio capture-stage workflow: initial Start once, then
capture points → End → immediately capture another region, with no second Start.
Too-few End clears temporary points and warns; axis-collinear Circle End clears
and warns. Both leave capture active and preserve earlier regions. Done is
available with zero temporary points, including zero regions. Empty successful
confirmation replaces previously committed overlays with the empty set.

Opening a new marking session must initialize its draft from the previously
confirmed descriptor set, as source u() at 460038 shallow-copies the currentMultiPointData array
and selects the last region/type. The current Session starts an empty draft, another known
source-derived gap. Initial Start preserves that set; region deletion plus empty
Done can clear it, while Cancel preserves the earlier committed set.

Guide/picker is distinct: its primary action is Start, not Done. No extra vendor
request is introduced by local End, clear/warn or capture resume. Confirm/Cancel
still require acknowledged exit. Real-device admission remains unchanged.

## Source and representation limits

Use the named source oracle and research note. Source Circle checks only all-X
or all-Y collinearity; diagonal collinearity is accepted by its descriptor
handler. Rectangle has no positive-area legal check and its SVG helper represents
zero width/height as a line. Returning to the first point after an intermediate
Line point can also produce an accepted zero-length Line. `ne` clones the
confirmed descriptors; it does not geometrically filter them.

The vendor capture model must distinguish a source-accepted descriptor from its
projection. Use a vendor-only typed region with finite captured coordinates,
shape, identity/selection and a projection outcome: finite path, finite circle,
or nonfinite derived Circle. Preserve source-accepted descriptors in the draft
and confirmed overlay set, including the zero-area cases. Never fabricate a
finite circle, serialize NaN/Infinity as coordinates, or relabel these cases as
source clear/warn outcomes. A zero-width Rectangle projects as a line; duplicate
Line preserves its endpoints. A nonfinite Circle remains a retained descriptor
with no finite circle projection. Its actual Studio DOM/plugin presentation is
still unobserved; qualify that separately rather than claim pixel parity.
Keep legacy model-only marking types and validation contracts unchanged.

Resource, coordinate, stale owner and transport errors are not native warning
outcomes. Exact source warning labels from pinned English locale are "Not enough
points to form a shape." and "The three points cannot be on the same line."
Empty confirmation proves visible stored-overlay clearing; source does not
replace ext.multiPointData in the empty branch, so do not claim cache identity.

## Required transaction boundary

1. End admission validates document, expected marking revision and current live
   owner; mark the operation pending. Include all accepted pre-boundary receipts.
2. The retained worker performs the existing bounded drain(true), publishes a
   boundary-ready result tagged with operation ID and the last accepted sequence,
   then pauses point consumption. It must not enter
   the old Review read/discard loop. Cancellation/revocation and a bounded pause
   deadline must remain effective.
3. Under Session lock and validated live owner, drain final boundary receipts,
   compute a staged typed outcome using exactly receipts through the tagged
   sequence watermark. Source-accepted capture appends its descriptor;
   source-invalid capture clears/warns. Under the SAME Session→owner critical
   section, successfully enqueue internal resume WITHOUT drain and then commit
   the staged store once. A fallible enqueue must precede publication. Bind the
   continuation to the exact operation ID, watermark and owner; it cannot be
   replayed or exposed as an adapter mutation. Post-resume points are exclusively
   part of the next capture.
4. Resume preserves sequence and queued post-boundary frames. Publish actual
   collecting readiness only after continuation acknowledgement. Preserve the
   warning while resuming; a new point may clear it as the current store does.
5. Done also needs a boundary: late accepted points must prevent exit/commit and
   remain captured, with collection resumed. An empty boundary may continue to
   exit. No overlay replacement before successful exit acknowledgement.
6. Failed queue admission, stale document/owner, timeout, cancellation or malformed
   transport data must fail visibly without partial region/overlay publication.

Boundary finalization must run from an owned completion notification even if
GUI/status polling stops. CLI/MCP requests must not leave the worker paused
until a later read happens. Use a bounded coordinator notification/callback
with weak Session lifetime and explicit cancellation/deadline/cleanup. Invoke
it after releasing identity locks, and retain Session→owner lock order. Reuse
existing execution machinery; do not add a runtime framework just for this
handshake. Do not wait for worker acknowledgement while holding Session or owner
locks. Deduplicate completion by owner generation, operation ID and watermark.
A dropped Session or expired operation must retire the pending
continuation without publishing state or replaying commands.

The completed boundary operation ID, not just its phase, is the authoritative
UI End-ticket completion marker. Old phase==review completion is no longer
valid. Do not clear a pending ticket on an old collecting snapshot. Keep public controller arguments
and all expected-document/revision guards; CLI/MCP call the same transactions.

## Implementation and proof slices

- Worker/device owner: typed boundary/pause/resume/exit continuation, deadline,
  sequence continuity, no additional wire writes; real-process transport tests.
- Store/Session: atomic final-receipt outcome, automatic capture continuation,
  warning outcome, guarded empty Done and acknowledged empty replacement.
- GPUI/CLI/MCP: continuous capture affordances, correct End/Done capabilities,
  region selection/deletion still available in the capture stage (preserving
  temporary points), warning presentation and completion binding. Remove repeated Start from the
  capture journey; legacy model-only marking APIs retain their contracts.
- Acceptance: actual private native input through the flag, valid End and next
  region WITHOUT Start; invalid End, warning and recapture; empty Done replacing
  an earlier region; interrupted/late-point Done refusal and recovery; small
  viewport controls. Attached adapters independently exercise their mutations.

Required regressions include stale owner/document, an extra pre-End receipt
changing validity, first post-boundary point retained, sequence continuity,
warning retention on resume, empty Done with/without racing points and failed
exit preserving committed overlays. Test End→resume→next point and empty Done
with NO intervening status calls, including cancellation and Session destruction. Pin the independent original-source corpus;
keep the simulator separate and trace only exit→enter→exit. Freeze the build and
reuse qualified native observers; no owner display or physical device operation.
