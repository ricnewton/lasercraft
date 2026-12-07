# Retained elliptical arcs

Status: native core verified with the Rust all-target suite, headless GPUI
regressions, strict Clippy and independent review. SVG A/a admission and physical
qualification remain outstanding. This representation extends the shared curve pipeline,
without frontend-specific geometry.

An arc stores a center C, two basis vectors U/V, start angle and signed sweep,
and an exact endpoint. Its ideal locus is
`C + U cos(start + sweep*t) + V sin(start + sweep*t)`, for `0 <= t <= 1`.
The previous segment supplies the exact start. Coordinates are millimetres;
angles are radians. A general affine transform maps C and endpoints as points,
and U/V using only its linear part. This retains skewed and reflected ellipses
without converting them to approximate cubic curves.

Validation must reject nonfinite fields, numerically collapsed bases,
unrepresentable arithmetic and inconsistent endpoints. A large translation is
not permission to accept a large endpoint discrepancy. Endpoint residual
allowances are capped at 1e-9 mm, and the represented world endpoints are
validated again after transformation: local rounding can hide disagreement
that a cancelling translation reveals. Exact coincident stored
endpoints can represent a near-full sweep after floating-point rounding; SVG
export must preserve that locus using multiple commands within the same contour,
since one SVG A command with coincident endpoints draws nothing.

Analytic bounds include endpoints and every in-sweep coordinate extremum.
Processing samples 256 equal angular intervals per arc, preserving the existing
Q/C sampling policy. With world-space basis vectors and
`F = hypot(norm(U), norm(V))`, the real-arithmetic chord interpolation bound is
`F * (abs(sweep)/256)^2 / 8`. Endpoint-forcing residuals are additional error;
downstream quantization remains separate. Floating-point trigonometry uses an
explicit engineering allowance, not an interval-certified libm guarantee.
Dense tests corroborate the analytic bound; they do not prove an arbitrary
floating-point error bound or physical machine accuracy.

Curve paths store native arc segments directly.
Save/reload, undo, transforms, preview and score/cut compilation use the shared
geometry. Export derives SVG ellipse radii/rotation from the transformed basis,
retaining sweep orientation and contour connectivity.

Resource limits remain shared with other curves: 1,024 segments and 65,537
processing points per curve, plus document/import aggregate caps. An arc counts
as one segment and 256 additional processing points. SVG command grammar,
endpoint-to-center conversion and omission semantics are a separate import
slice; native schema support alone does not establish A/a import support.

The source semantics are specified by [W3C SVG paths](https://www.w3.org/TR/SVG/paths.html#PathDataEllipticalArcCommands)
and [arc implementation notes](https://www.w3.org/TR/SVG/implnote.html#ArcImplementationNotes).
The basis representation and sampling policy are Lasercraft decisions, not
claims of exact Studio geometry or motion equivalence.
