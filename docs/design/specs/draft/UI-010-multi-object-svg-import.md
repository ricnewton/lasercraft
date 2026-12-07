# UI-010: multi-object straight-vector SVG import

The reviewed groundwork contract is [approved/UI-010](../approved/UI-010-multi-object-svg-import.md). Closed-contour compilation remains pending the separate native oracle.

The C1a ordinary-import extension accepts nested `g` elements with inherited
`fill`, `stroke`, and `stroke-width`, plus inline style overrides. It composes
group and leaf transforms in SVG source order using column-vector affine
coordinates and converts each transformed point to the existing physical unit
profile. It preserves quadratic and cubic control points. Rectangles stay
rectangles only when their transformed corners remain exactly axis aligned;
other rectangles become closed five-point paths. Reflections are supported;
singular or non-finite transforms reject the entire import.

This parser flattens SVG groups into ordered leaves. The controller still
creates its one import group for multiple leaves, so source group hierarchy is
not retained. Transform lists are capped at 32 functions across the file and
group nesting at 32 levels. Root `transform`, editor metadata, visual effects,
and unknown attributes remain unsupported. The existing single-rectangle
reference import and Studio72 pixel conversion are unchanged.

The C1b extension splits each SVG `M` contour into an ordered leaf. `Z` adds
one exact closing line when needed, and a Bézier that already returns to its
start stays closed without another segment. Relative `m` after `Z` starts at
the closed contour's start. The manufacturing preview quantizes each leaf
independently and rejects closed curves with fewer than three distinct emitted
vertices. It starts each leaf with travel motion, so separate SVG contours do
not acquire a connecting cut. Curve persistence uses the existing retained
geometry schema.
The importer caps the aggregate estimated manufacturing sampling work at
262,144 points across all imported leaves.

A selectable unit profile, arcs, smooth `S`/`T` commands, editor metadata,
visual effects, and general paint remain unsupported. This is not a general
Inkscape import contract.
