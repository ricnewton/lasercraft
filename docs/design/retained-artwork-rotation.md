# Retained artwork rotation

13 October 2026. This is an implementation contract, not Studio parity or native UI acceptance evidence.

`CurveTransform` retains an orientation-preserving nonsingular affine map. Its existing scale and translation fields remain backward compatible; default-zero `skew_x` and `skew_y` supply the off-diagonal matrix coefficients. Kurbo provides affine composition and inversion. Negative diagonal coefficients are valid under rotation; finite positive determinant is the guard. Zero cross terms are omitted from serialized metadata. Existing document readers reject unfamiliar fields rather than silently discarding rotation.

The shared `rotate_targets` operation rotates normalized target leaves once around their union's world-coordinate center. Positive degrees rotate clockwise on the downward-positive canvas. A complete edit validates before committing one undo entry. Groups, IDs, processing and material assignments remain unchanged. Text retains its font and editable source; changing text preserves its affine orientation. Bitmaps retain immutable source assets. Rotated rectangles become exact closed linear CurvePaths with the same ID. Lines and existing polylines rotate their points. Curve processing and SVG export use the retained affine geometry.

Position and dimension edits operate on world-axis bounding boxes. Nonuniform resizing after rotation may introduce shear; it must preserve both affine cross terms. This is not a claim of Studio's local-axis handle semantics. The GUI's numeric `Rotate by` field applies a relative angle and resets to zero after acceptance.

Bitmap preview uses inverse-mapped source pixel centers. Prepared raster output retains the exact existing diagonal preprocessing policy for unrotated artwork. Rotated or sheared artwork uses the separately identified `AffineNearestSixSamplesPerMm` policy, with white outside the transformed footprint. It remains subject to existing opaque-grayscale source restrictions and allocation/scan limits. This affine sampling policy is modelled and requires independent Studio pixel comparison before compatibility qualification.

Existing Rectangle Fill retains its qualified exact output. A closed convex four-line retained CurvePath can also produce horizontal scan intersections with existing settings and overscan guards. This added scan policy is modelled; arbitrary curves, concave outlines, unsupported settings and multiple Fill elements remain subject to existing explicit refusals.

Hit testing uses actual world contours with Kurbo nearest-segment and winding operations. Empty corners of rotated bounding boxes must not capture selection or start a drag. Core/adapter regression tests do not establish native pointer usability; integrated private-display acceptance remains required.
