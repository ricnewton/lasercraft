# Vector engraving area

Owner-directed behavior, 24 October 2026: Engrave offers **Fill** and **Outline**
for native vector artwork. This extends the retained Fill operation; Score and
Cut remain single-path operations. Bitmap engraving remains grayscale imagery.

Fill engraves the enclosed region. Outline engraves a band centred on every
edge, with a finite width of 0.01–20 mm (default 0.5 mm), round joins and round
caps. Circle, rectangle, polygon, star, polyline, curve and text boundaries use
this shared geometry. Text preserves all glyph contours/counters. Open paths
use Outline; choosing Engrave or creating an open shape with remembered Fill
selects Outline automatically. Fill is disabled for selections containing open
paths. Processing still refuses invalid/degenerate geometry and resource excess.

The editor exposes mixed engraving styles/widths and sparse edits for selected
leaves or groups. An edit is one guarded controller transaction and Undo step.
Invalid width keeps the draft editable; Enter/Apply commits and Escape resets.
Fill and Outline support Tab and Enter/Space. Operation controls work for
multi-selection and mixed vector groups. Material changes preserve style and
width; recipe values may update machine settings without changing the artwork's
engraving area. Outline width is measured in document mm, after the object's
transform. Resizing artwork does not scale this retained width.

`FillSettings` adds `engraving_style` (`fill` / `outline`) and `outline_width_mm`.
Omitted fields load as Fill / 0.5 mm, and default values are omitted on save to
preserve old fixture serialization. CLI/MCP full and sparse settings use the
same fields and controller guards. `set_targets_vector_operation` chooses the
operation for vector selections atomically, with selection/document guards in
the attached adapters. No stale selection or partial group edit is permitted.

Geometry uses the existing pinned kurbo stroke expansion. The generic scanner
uses bounded nonzero-winding intervals, respecting holes and concavities.
Every separate interval begins with laser-off Entry before Powered; G-code
explicitly emits S0 when crossing a gap after a powered span. Existing filled
rectangle and convex-outline cases retain their qualified scan generation.
Generic Outline/general Fill behavior is modelled geometry, not newly observed
Studio byte parity. Existing one-pass regular bidirectional Fill constraints
and resource limits remain in effect.

The bubbles example uses eight native Ellipses with Outline 0.5 mm and a native
hexagon Cut. SVG remains an exchange representation; processing settings live
in the `.lcraft` project.

Verification: [native editor, adapters and standalone simulator journey](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/engraving-outline-20261024/README.md).
