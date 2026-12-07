# Framing regions and cutting order — proposed improvements

25 October 2026. Proposal, not implemented or physically qualified. The owner
reported unnecessary head repositioning, one oversized frame for separated
pieces, and excessive cut travel on the active OFFCUT plain fit sheet.

## Framing return position

Current FramePositionRecord, whole-design planner and frame-job renderer reject
return XY outside 0–300 mm. Framing emits a final move back to the observed start.
The previous repair preserves the connection on refusal; it does not remove this
restriction. A readable coordinate is not automatically a qualified motion target.

Studio returns to the cached pre-frame XY. Distinguish finite position observations, valid
artwork/frame bounds, and the supported mechanical return envelope. Characterize
signed/over-bed return values from the pinned implementation and existing
captures before changing motion admission. Do not clamp coordinates, silently
home, or widen all motion bounds. Regression: valid frame with head at prior
mark endpoint, invalid artwork, missing position, cancellation and same-owner retry.

## Automatic regions

The inspected sheet contains four cut paths: a top126×30 mm comb and a bottom
70×35 mm cluster with an inner square. Their vertical separation is about192 mm;
the two lower outer paths are10 mm apart. Desired result: two frame rectangles.

1. Use transformed bounds of actual output-enabled artwork on the active sheet
   (or explicit selected-output scope), including analytic curve extrema.
2. Join overlapping/contained bounds and bounds within a physical gap threshold.
   Start by evaluating a10 mm gap, inclusive with numerical tolerance; this is a
   proposed adjustable default, not established product behavior. Use minimum
   Euclidean rectangle-to-rectangle distance, not centre distance or screen pixels.
3. Connected components form spatial clusters. Union each component's original
   bounds, then outward-round the resulting frame. Editor grouping alone must
   not force distant offcuts into one frame. An inner hole stays with its outline.
4. Preview numbered rectangles before starting. Offer One frame (the default,
   matching xTool Studio, which traces one bounding rectangle around everything
   it will output) and Auto regions; show the gap threshold only in Auto regions. Chain-connected artwork remains one
   cluster by definition; preview makes this predictable. Do not silently cap or
   drop clusters—report a resource limit and allow the one-frame option.
5. Trace each rectangle once, with non-cutting travel between them, as one
   cancellable operation. Validate the complete ordered plan and bind it to the
   document revision before admission. Preserve the established zero-power and
   completion/stop contract; multiple independent uploads are not an implicit
   substitute for a reviewed multi-region job.

Confirmed material regions can supply an explicit per-offcut mode when artwork
is uniquely contained. Partial/ambiguous containment must not discard geometry
or arbitrarily assign it. Material outlines and artwork frame boundaries remain
different concepts. The currently inspected session had no restored marked areas.

Test empty/single/nested/rotated artwork, exact gap boundaries, long thin shapes,
remote leaves in a group, chain-connected clusters, output exclusions, degenerate
bounds and edges, preview/program agreement, stale edits and cancellation between
regions. Use a synthetic copy of the four-path layout, not a private design fixture.

## Cutting order

The inspected saved mode is Stable layer, then priority. Inner square: layer10,
priority3. Top comb:20/1. Lower outer:20/2. Lower right:20/4. These constraints
explain the observed inner-bottom → top → outer-bottom → right-bottom route.
`processing::order_processing_items` sorts those keys; `vector_planning` builds
separate planning buckets, so travel optimisation cannot reorder between them.
This is not intentional cooling; no thermal strategy exists here.

Recommended automatic mode: derive true closed-contour containment dependencies
(inner before enclosing cut), preserve necessary operation/pass constraints, then
choose nearby eligible contours with deterministic tie-breaking. Improve travel
only without breaking dependencies. Do not infer containment from bounding boxes
alone. Open/intersecting contours need explicit handling. Deliberate manual layer
priority remains an override. Preview should show order and non-cutting travel.
Do not change the owner's current saved priorities without an explicit edit.

Regression: the separated four-path layout should finish the nearby lower work
before travelling to the upper piece when starting near the bottom; inner square
must precede its outer boundary. Also cover nested holes, curves, touching and
crossing paths, multiple passes, mixed operations, manual override and stable ties.
Cooling, if added, must be an explicit separately validated strategy.
