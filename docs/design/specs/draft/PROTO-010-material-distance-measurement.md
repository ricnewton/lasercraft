# PROTO-010 — material-distance measurement

Status: static source contract, pending attended qualification. Target Studio
1.9.11 / M1 Ultra extension 1.9.36.

## Intended workflow

Provide Studio's Automatic Distance tool alongside manual material-distance
entry. Display millimetres and distinguish a measured reading from a manually
entered value. Share the operation and result through GUI, CLI and MCP.
Measurement is a separate operation from material-area marking.

The inspected client reads head position and attitude, applies the selected
head's touch offset, moves to the measurement position, measures, applies its
measurement offset, returns the head and updates the distance field. This is
an active device operation, not a passive status query. Preserve measurement
failure and uncertain completion; do not invent a successful reading or retry
ambiguous movement automatically.

## Source observations and unresolved facts

The planar manual field accepts 0–33 mm. The measurement consumer transforms
`value` using `round(value / 10 - measureOffset, 1)` and clamps negative results
to zero. Consumer error codes distinguish above range (4), below range (7) and
interruption (6). These are client observations, not a verified wire schema or
proof of the sensor's datum, units or accuracy.

Qualification must establish the raw request/response envelope, selected-head
offset provenance, sensor datum relative to material and bed, refusal states,
movement/return completion, timeout/cancel behavior, and how readings become
stale after material, head or placement changes. Do not equate a distance
reading with material thickness without evidence.

## Acceptance evidence

Observe Studio with the operator present, using known flat material and recorded
head/calibration/firmware facts. Capture request ordering, errors and final head
position; compare readings against independent measurements. Establish the
normal stop procedure before exercising motion. Then implement typed states,
revision/context guards and tests covering success, refusal, interruption,
disconnect, invalid readings and uncertain return movement. Verify the native
UI and CLI/MCP produce the same measured result and provenance. This draft does
not claim a qualified device operation.
