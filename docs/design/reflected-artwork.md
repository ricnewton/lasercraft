# Signed affine artwork foundation

17 October 2026. Retained-model and shared-controller implementation for
horizontal/vertical Flip. Native input, visual parity and received Process output
have separate acceptance gates; their status must not be inferred from this design.

Document20 stores finite nonsingular affine transforms of either sign for existing
CurvePath, Text, Bitmap, Ellipse, RegularPolygon and Star. Coefficients and editable
payloads are retained; no glyph/path/bitmap flattening or source rewrite is needed.
The current version is centralized in `model::DOCUMENT_VERSION`; files from older
versions are refused, not reinterpreted.

Direct current transforms require finite coefficients and a finite nonzero Float64
determinant. No arbitrary epsilon is introduced. Existing geometry/page/resource
limits still apply. Inverse bitmap consumers additionally refuse nonfinite inverse
coefficients or mapped sample coordinates instead of returning silent blank pixels.
The source bitmap PNG/RGBA hashes and bytes remain immutable.

Portable artwork fragments remain strict current-version documents, like project
files. Their envelope version is unchanged. Older embedded artwork is not
silently admitted through fragment decoding. CLI and MCP share that core.
MCP's asset-free document schema exposes signed/skew coefficients, optional
project names and retained closed curves.
Bitmap assets continue to require the self-contained project route.

SVG arc export derives sweep from transformed basis orientation. Current ordinary
planning transforms retained commands before native uniform/equal-length staging;
reflection must not flatten data or silently substitute independent sampling. The
foundation tests exercise literal cubic/Arc/ellipse endpoints and sweeps, retained
Text outline points, ordinary sampler provenance, cold projects, fragment copying
and source identities. These are software/model checks, not new original native
outputs or physical evidence.

Reflected raster preview and affine grayscale processing use the existing nearest
inverse mapper. That processing policy remains **MODELLED**, even for a pure Flip;
it has not acquired Studio resizer equivalence by changing the accepted transform.
The asymmetric same-grid tests verify direction and immutability, not arbitrary
resampling parity. Current world-layout bounds also retain their prior analytic/
sampled branches; use the source-bound Flip contract
for the dedicated pivot provider instead of treating editor target bounds
as reference-equivalent. A complete Flip delivery still requires all existing kinds,
shared guarded actions, history, native gestures, persistence and received output.


## Rectangle and pure selection reflection increment

The next increment retains Rectangle's positive AABB plus strict optional
`RectangleReflection { x, y }`. Identity is omitted on save; a rectangle without it
is identity. Two bits preserve both
starting corner and winding, including XY's distinct starting corner. A canonical
oriented-corner helper feeds rendering, SVG, Score source/motion, ordinary vector
source association and the existing Rectangle-to-CurvePath rotation promotion.
Bounds editing, alignment and positive scaling preserve the bits.

`flip::reflected_document` builds a validated candidate from one explicit world
pivot and resolved selection. It preserves all nine kinds, ordered Path/Line data,
editable local geometry, images, profiles, Output, groups and layer ordering.
It does not choose the pivot, mutate a session, commit history, or admit a UI action.
The shared controller now chooses the pivot and commits the candidate as described
below. Native acceptance remains separate. Rectangle Fill's world-bound hatch
behavior is unchanged and reflected hatch parity is unqualified.


## Retained Line and Path frames

Line and Path retain local ordered geometry plus an optional `CurveTransform`.
Identity is omitted on save; files without the field are identity. MCP's
asset-free schema exposes both frames. World-coordinate validation and resource
limits remain.

Reflection, rotation and positive scaling compose the world matrix while retaining
local geometry. Rendering, selection, SVG, scoring and ordinary planning consume
world coordinates through shared accessors. Score provenance retains local points
and the transform. Identity access avoids needless arithmetic on authored floats.
A translation that changes only matrix metadata but no world geometry is refused
without mutation or history. Score retains its established diagnostic order for
identity Paths; frame projection validates transformed Paths separately.

This representation is necessary for Studio's positive local padding on zero-width
or zero-height Line/Path bounds. Padding a new world box after every Flip moves the
pivot and breaks double Flip. Retaining the local frame preserves padding through
reflection, rotation, scaling and cold project reopen.

## Pivot, shared actions and history

`flip_bounds::selection_bounds` resolves nested selections once, builds each
source-derived local box, projects its four corners, then unions the world boxes.
The controller uses that aggregate center for every selected leaf. It does not
substitute per-object centers or the editor's general-purpose analytic bounds.
The pinned cubic, quadratic, endpoint-Arc, primitive and bitmap source witnesses
are in the evidence archive under
[`flip-*-source-20261017`](../evidence-index.md).

`flip_targets {targets, axis, expected_selection_epoch?}` accepts `horizontal` or
`vertical`. GUI, CLI `object flip` and MCP dispatch the same controller. Session
admission preserves document/revision and selection guards, refuses pending edits,
and invalidates stale previews. One accepted Flip records one retained history
event even when its visible geometry is equal; Undo/Redo advance the live session
revision once. Revision overflow is checked before mutation. Ordinary unrelated
no-op transform behavior is unchanged.

The GPUI entry is the existing Reflect toolbar menu, with horizontal/vertical
choices, hover hints and Shift+H/Shift+V shortcuts subject to editor focus guards.
Native menu, keyboard, focus, tooltip, resize and persistence evidence is required
before reporting this as a usable GUI delivery.

## Remaining boundaries

Text uses retained resolved glyph outlines with the source local-box sampler.
Exact original font, glyph placement and whitespace correspondence is unqualified.
Canonical near-full CurvePath arcs use the admitted two-command endpoint route;
exact full sweeps remain refused by the existing retained-Arc validator. This is
distinct from the original direct full-ellipse provider. Bitmap resampling remains
modelled. No software test establishes physical cutting or calibration results.
