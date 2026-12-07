# SVG import coordinates and compatibility profiles

The current ordinary import uses the observed Studio72 pixel conversion, as
specified by [UI-010](specs/approved/UI-010-multi-object-svg-import.md) and
measured in UI-011. Preserve that default and
the historical one-rectangle parser while expanding admitted geometry.

This differs from CSS absolute units, where one inch equals 96 pixels.
Ordinary design import now accepts an explicit `svg96` profile (25.4/96 mm per
pixel), while `studio72` (25.4/72 mm per pixel) remains the default. This option
reaches GPUI, CLI and MCP through the same controller method. It applies only to
pixel dimensions on the SVG root; physical roots and leaf user coordinates do
not change. The one-rectangle legacy parser and actions retain their former
strict input and scale. Imported geometry is stored in physical millimetres, so
changing the import preference never rescales saved work.
[CSS absolute lengths](https://www.w3.org/TR/css-values-4/#absolute-lengths).

Affine group/leaf transforms are applied in SVG user coordinates before the
root viewBox-to-millimetre mapping. With column vectors, accumulated transforms
are parent times local; transform-list entries are postmultiplied in source
order. Every endpoint and retained Bézier control point is mapped. A rotated or
skewed rectangle becomes its actual closed contour, never its axis-aligned bounds.
Root transforms have different ordering and remain explicitly unsupported until
implemented separately. [SVG coordinate rules](https://www.w3.org/TR/SVG2/coords.html).

Group styles inherit and are overridden by element presentation attributes,
then inline style. Effective leaf presentation is validated, including overrides
of an ancestor's values. Unsupported visual effects cannot be dropped while
claiming the visible design has been preserved.
[SVG presentation attributes](https://www.w3.org/TR/SVG2/styling.html#PresentationAttributes).

Ordinary multi-element import now retains nonempty source groups and their root,
including unary ancestors, with one placement and history entry. The
[hierarchy contract](svg-hierarchy.md) distinguishes source element counts from
emitted contour counts and records compound-path, group-name and merge limits.
The original grouping witness
provides the bounded ancestry rule; [single-member groups](singleton-groups.md) supply its retained
representation. Closed Béziers and independent subpaths are now retained as separate ordered
leaves; processing starts each contour with travel and never adds a connecting
cut. Closed curves must retain at least three distinct quantized vertices and
an exact repeated endpoint. Import sampling work is capped at 262,144 estimated
points, and each distinct-vertex check uses at most three candidates. Editor metadata, smooth
path commands, arcs, other primitives and richer paint support remain explicit
ordinary-export gaps. Passing the current corpus is not general Inkscape parity.

## Physical root dimensions

Matching root width/height suffixes `mm`, `cm` and `in` use factors 1, 10 and
25.4 after the existing root/viewBox ratio. Both dimensions must use the same
supported unit and produce finite, positive, uniform scale. This preserves
representable ratios without first multiplying an enormous physical page.
Canonical geometry, processing coordinates and subsequent editing remain mm;
Studio72/SVG96 only select the pixel factor. Root-unit admission is shared by the
legacy rectangle and ordinary-design parser; other existing admission limits
remain unchanged. Independent pre-change bytes, refusal atomicity, actual
CLI/MCP and native chooser proof are retained in the
[physical-unit checkpoint](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/studio-discovery/svg-physical-root-units-20261011/README.md).

## Bare numeric root dimensions

Bare positive ASCII decimal/exponent width and height now share the selected
pixel profile. They form a separate family, so bare/px mixed roots remain
rejected. Unknown suffixes and nonnumeric spellings remain Unsupported; malformed
numeric candidates are Invalid. Finite positive uniform scale, viewBox and all
existing geometry/whole-input limits still apply. Display units do not alter
import scaling. [Unitless checkpoint](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/studio-discovery/svg-unitless-root-units-20261011/README.md)
records exact old programs,65 passing SVG tests and actual CLI/MCP/native chooser
proof under both profiles. The initial failed Studio72 native attempt is retained
separately; a subsequent focused, monitored run qualified without code changes.
