# Workflows after the first cutting release

The first three milestones remain ordinary SVG laser cutting, shared MCP/CLI
control, then a coherent Studio-grounded GPUI interface. Full Studio parity
remains the eventual target. Decisions below were agreed with the owner on
10 October 2026; they specify desired behavior, not qualified device capabilities.

## Crosshair placement and framing

The next hardware workflow captures two physical corners using the crosshair
to define a usable material area. This rectangle is a placement boundary, not
a cut shape. Imported designs are arranged within it. The normal workflow
offers crosshair framing around the design bounds; the operator inspects
placement, uploads, and starts with the cutter's physical button. Precise
marking/motion/framing protocols and stop behavior require owned-device
research and attended qualification before implementation is declared usable.

## Practical editing, then the full editor

The next editing acceptance case imports a design, resizes, duplicates and aligns
it, then adds a text label. Per-object processing settings and explicit operation
order support scoring the label before cutting the outline. Practical editing is
an intermediate stage toward the full Studio-style editor, not a reduced final
product. All interfaces retain the same document, guarded edits and Undo history.

## Material catalogue and offline workflows

Mirror Studio's material catalogue first; add local editable recipes afterward.
Cache the catalogue locally with optional updates. After initial setup/download,
local editing, positioning and catalogue lookup work offline. Missing exact
head/material/thickness matches require an explicit choice; no nearby recipe is
automatically substituted. Catalogue provenance and compatibility are recorded;
availability does not imply a recipe has been qualified on this cutter.

## Deferred camera workflow

Camera positioning is lower priority because the owner primarily uses crosshair
placement. Its initial acceptance case remains one flat sheet: capture the bed,
place designs, verify scale and cut. Measured placement error must be within 1 mm
across the usable bed, proved against physical marks at several positions. Fresh
capture and valid calibration are required for camera-positioned upload, with
explicit manual-placement fallback. Multiple separate pieces and curved/rotary
objects are later work. The accuracy value is a target, not an established result.

## Crosshair tool parity clarification

Match Studio’s crosshair marking toolset, including rectangle, circle and irregular regions, plus its tool for measuring distance to the material. Rectangle/two-corner marking is the first acceptance case, not the final toolset. Verify the exact available shapes, point sequences, region meaning, cancel/edit behavior and measurement interaction against Studio before specifying or claiming parity. Preserve unknown/failed distance readings; do not silently supply a manual value as a measured value. Device motion/measurement/framing behavior requires the staged hardware procedure.

## Inspected marking tool names

Static Studio 1.9.11 inspection identifies rectangle (two points), circle (three),
polygon (at least three, closed point by point), and line (two). The irregular
region described as freehand in discovery is a polygon in this modal; continuous
freehand input was not found. Match these observed tools rather than inventing a
continuous gesture. See the source trace.

Automatic Distance is an active head-movement/measurement workflow separate
from manual entry and area marking. Raw event/measurement envelopes, coordinate
datum and physical results remain qualification gates.
