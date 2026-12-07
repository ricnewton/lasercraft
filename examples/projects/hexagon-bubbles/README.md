# Hexagon bubbles

Open **[outline.lcraft](outline.lcraft)** for the intended bubble design:
eight **0.5 mm wide engraved rings**, with untouched centres, followed by a
hexagon **Cut**. All bubbles are native editable Ellipses; the six-sided hexagon
is a native Polygon. All nine shapes form one editable group. No bitmap or SVG
import is used to build this project.

Select **Engrave (8)** to edit the bubbles together. Under **Engrave area**, choose
**Fill** for solid disks or **Outline** for rings, and set **Outline width (mm)**.
The saved example uses 0.5 mm. The band is centred on the circle edge, extending
0.25 mm inward and outward. Scaling a circle keeps its retained outline width.

- Hexagon size: 60 × 51.961524 mm; upper-left at (20, 20) mm on a 300 × 300 mm bed.
- Circle radii: 3, 5, 3, 7, 3, 3.5, 2, and 2 mm.
- Engrave: 40% / 200 mm/s / one pass / 100 lines per cm.
- Cut: 90% / 6 mm/s / one pass, after all eight engravings.
  These are simulator/workflow settings, not physical material qualification.
  Choose settings for your material and measure Distance for the actual setup;
  neither measurement nor connection is saved here.

[outline.svg](outline.svg) is the editable vector exchange artwork with 0.5 mm
circle strokes and a separate red hexagon. SVG carries no laser settings;
opening the native project preserves the engraving styles and processing order.
Importing SVG does not automatically assign Engrave Outline from stroke width.

## Comparison projects

- [score-outline.lcraft](score-outline.lcraft) and
  [score-outline.svg](score-outline.svg) preserve the earlier native-circle
  example. It traces single Score lines; it is not the engraved-ring design.
- [filled-reference.lcraft](filled-reference.lcraft) preserves the original
  SVG-imported test with eight solid filled engravings and a cut hexagon.

The [generator](../../../verification/src/fixtures/generate_sample_projects.rs)
and its [native engraved-ring module](../../../verification/src/fixtures/engraved_bubbles.rs)
use shared controllers and the project codec. Verification checks native shapes, saved/reopened
processing, powered moves within the rings, laser-off crossings of the centres,
and the final hexagon Cut. Generation does not depend on `target/`.
The filled reference was copied from the original recovery project on
24 October 2026 and is not regenerated.
