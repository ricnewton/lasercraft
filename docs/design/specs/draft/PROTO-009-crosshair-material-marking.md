# PROTO-009 — crosshair material-area marking

Status: static source contract, pending attended protocol qualification. Reference:
Studio 1.9.11 / M1 Ultra extension 1.9.36.
This draft does not authorize motion or establish a firmware response schema.

## User workflow and observable tools

Mark a material region using the cutter's crosshair and point-marking button;
place imported SVG artwork within that region. The region is an overlay/boundary,
not artwork that should be emitted as a cut. Offer framing around design bounds;
the operator checks placement before upload and physical-button start.

The inspected marking modal supports rectangle (two points), circle (three),
polygon (at least three, explicitly closed), and line (two). Its irregular-area
input is point by point; no continuous freehand gesture was found in that modal.
Support multiple marked shapes, select/delete, undo last point, and explicit
finish/cancel behavior. Reproduce observed enabled states and recovery once
recorded; a visible control is not proof of its complete behavior.

## Static operation boundary

The modal exits then enters area-calibration mode and listens for
`handleReceiveMultiPoint`. A physical button generates the point event; the
inspected UI does not issue a per-point request. New API descriptors use PUT
`/v1/peripheral/param`, params `{type:"calibrate_area"}`, data `{action:"enter"}`
or `{action:"exit"}`. Legacy descriptors use POST `/peripheral/calibrate_area`.
These are installed-client descriptions, not captured wire exchanges.

The consumer takes `{x,y}`, rounds to one decimal, skips a repeated consecutive
point, and replaces the last point after a fixed shape limit. Confirmed UI data
has shape type, points, selection, ID and handled state. It is stored under the
canvas-specific `mark_position` key and consumed by the region overlay and
artwork-area checks. Do not assume this is saved-project persistence or infer
clipping/automatic placement from a bounds-check call.

## Missing protocol evidence

- Raw point-notification outer envelope, route/type/channel and correlation.
- Physical XY datum, units, crosshair/head offset and calibration linkage.
- New-route response transformation, enter/exit refusal and interruption behavior.
- Whether regions survive save/reopen and connection/device changes.
- Exact artwork containment behavior for circles, polygons, overlapping regions
  and boundary contact; no clipping behavior is established.
- Physical framing request, traversal, stop/cancel and lifecycle events.

Circle geometry must be finite and non-collinear. The inspected UI check only
rejects horizontal/vertical collinear triples; that weak check does not justify
accepting a general collinear triple that cannot define a circumcircle.

## Qualification and implementation proof

With the operator present, capture ordinary Studio marking of known physical
points, exact bounded request/event shapes, head/calibration/firmware facts, and
before/after region/project state. Establish a working stop method before active
calibration/framing; follow the project's staged hardware procedure. No automatic
retry of ambiguous movement or configuration.

Then provide typed commands/events and original geometry fixtures, shared
GUI/CLI/MCP controllers, document/device revision guards, and tests for separate
material versus artwork geometry, stale device/context invalidation, invalid
points, cancel/refusal/disconnection and Undo. Exercise the actual native marking
workflow and measure the resulting placement; static fixtures alone cannot prove
physical alignment or device acceptance.
