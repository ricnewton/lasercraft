# UI-008: single-rectangle SVG import

Status: **approved for the bounded SVG rectangle slice**, 10 October 2026. Coordinator `/root` approved parser breadth and placement policies; Astra `/root/astra_planner` reviewed the observation, static derivation, parser, and implementation boundary. This contract supports normal repeated imports, with no root100-only or fresh-document-only restriction. Sources: UI-011, installed-parser derivation, and original [mm](../../../../tests/fixtures/specs/draft/fixtures/UI-008/rectangle-mm.svg), [px](../../../../tests/fixtures/specs/draft/fixtures/UI-008/rectangle-px.svg), and [scaled mm](../../../../tests/fixtures/specs/draft/fixtures/UI-008/rectangle-scaled-mm.svg) fixtures. This covers one unfilled rectangle; general SVG and Studio project compatibility remain broader targets.

## Reference evidence

- Import rail click → native Open → selected Rectangle. The tooltip advertises Ctrl+I; the shortcut itself was not exercised in this reference observation.
- The original mm fixture imports as 40×30 mm centred at 150/150; px imports as `(40×25.4/72)` × `(30×25.4/72)` mm centred at 150/150 in a fresh project.
- Root200mm×100mm/viewBox100×50 and rectangle40×20 imports as 80×40 mm. Repeated same-file import centres are 150/150, then154/154; Undo removes the second rectangle; reimport centres at158/158. The first rectangle remains unchanged.
- Use geometry tolerance 1e-9 mm for these fixture results, not vendor floating-point serialization or rounded toolbar text. Undo does not reset the observed import-placement sequence. Static derivation establishes the advance/wrap rule below; the exact vendor lifecycle callback that resets the store remains unresolved.

The combined parser applies width-derived scale to bounding-box width and height. Mismatched aspect ratios remain outside this revision; the source fact is not a claim that all SVG layouts use this formula.

## Approved pure parser contract

`parse_svg_rectangle(bytes: &[u8]) -> Result<SvgRectangleCandidate, SvgImportError>`, where candidate contains `width_mm` and `height_mm` only. No file/network I/O, IDs, centring, placement counter or editor mutation. Error categories: Invalid, Unsupported, TooLarge, with static messages rather than source text. Use pinned cached `quick-xml = "=0.41.0"`; root/source is bounded to1MiB UTF-8 as local application policy.

Supported shape/lexical profile:

- SVG namespace root, exactly one direct `rect`. XML whitespace, comments and UTF-8 declaration may be accepted without changing the geometry. Validate the entire document, namespace and duplicate attributes; unknown semantic attributes/elements fail rather than being ignored.
- Positive finite root width/height with the **same explicit unit**, either `mm` or `px`. Unitless, mixed-unit and other-unit roots remain explicitly unsupported in this revision, even though static evidence identifies a unitless conversion branch.
- Mandatory viewBox containing four finite numbers; its width/height are positive. Origins may be nonzero. Root numeric width/height ratio must match viewBox width/height ratio within relative1e-9. Reject mismatch rather than guessing preserveAspectRatio/meet/slice behavior. No explicit preserveAspectRatio override is supported yet.
- One rectangle with finite bare-numeric x/y (optional, default0), positive finite bare-numeric width/height. Source x/y may lie outside the viewBox: native bounding-box import is not established to clip at the root. They do not determine the centred page position in this subset.
- `fill="none"` and a black stroke (`#000`, `#000000`, or case-insensitive `black`). Optional stroke-width is finite nonnegative bare numeric; its default is1. Stroke width is not a literal0.2 fixture gate and does not enter geometric dimensions. This revision imports outline geometry, not stroke styling; the model does not preserve an SVG's stroke width. No fill/colour/style equivalence beyond this subset is claimed.
- No transforms, rounded corners, groups, other geometry, CSS, linked resources, DTD/entity declarations or executable content. Do not fetch resources, execute content, flatten unsupported geometry, or partially import a document.

For this profile, let `U=1` for mm and `U=25.4/72` for px, and `S=(root_width_numeric / viewBox_width) × U`. Return `(rect_width × S, rect_height × S)`; results must remain finite and positive. The controller applies current document bounds afterward. Source offsets/viewBox origins are not inserted as page position. Do not limit ordinary root/viewBox sizes to the three fixture values.

Parser acceptance: all three fixtures; whitespace/attribute reordering; arbitrary positive matching-aspect root/viewBox sizes; nonzero viewBox origin and off-viewBox rectangle coordinates; supported black aliases/stroke widths; malformed/duplicate/nonfinite/overflow/zero/oversize input; each unsupported semantic category. No partial candidate on failure. Source/style restrictions are explicit application subset limits, not a claim that Studio rejects those files.

## Shared controller and adapters

One controller method must perform final dimensions/placement validation and commit one native editable Rectangle with stable ID and selected state. Validate complete next document and all relevant counters before mutating. Selection is part of the paired history snapshot, not a post-commit GUI-only change. Import keeps document identity and extent, changes revision/dirty state once and supports one Undo. Redo consistency is a local history policy until separately observed.

The same parser/controller path serves GUI and standalone/attached CLI/MCP. Proposed actions are `import_svg {svg}` and `import_svg_file {path}`. Attached calls require document ID/revision; import appends and is not a document replacement, so it takes no discard acknowledgment. Unknown fields are rejected. File input is bounded before unbounded allocation; no arbitrary URL input. Import during an unfinished Vector edit rejects without discarding it. Device observations/caches remain independent.

## Placement state and viewport

One small nonhistorical controller value, `ImportPlacement { next_center, view_bounds }`, serves all import entrypoints. It is not part of document Undo snapshots or serialized document geometry. No import-count multiplication, special fresh-context framework or general camera subsystem is required.

1. Start an import using a copy of `next_center` as its geometric centre. Top-left is that centre minus half the parsed width/height. Validate the final native rectangle and complete next document before committing anything.
2. Compute the candidate next centre by adding4mm to both axes. The finite view bounds include all four boundaries. If the **advanced** point is outside any boundary, replace that candidate with the current visible-view centre; otherwise retain it. The returned/current import point is unaffected by this wrap decision. Commit geometry, selection and new placement state together only after all validation succeeds.
3. Undo/Redo restores geometry/selection but does not rewind or increment placement state. The observed sequence on the default view is centre150/150, centre154/154, Undo, then centre158/158. Failed, cancelled, stale, out-of-bounds or otherwise rejected imports leave both geometry and placement unchanged; this failure atomicity is a deliberate application policy, since vendor failure-counter behavior was not observed.
4. The GUI publishes its actual drawable canvas rectangle converted to document coordinates using the same rendered page origin/scale used for pointer mapping. Publication is guarded by document identity; reject stale-document or nonfinite/degenerate bounds. Updating view bounds alone changes no document revision, dirty state, history, or `next_center`. Thus attached CLI/MCP imports use the current owner's shared view. Do not reset the next centre on every repaint, zoom or view publication.
5. Fresh/new/replaced documents initialize `next_center` to the document midpoint and default view bounds to the document extent. The default300×300 first centre150/150 matches the fresh-project observation. Other extents, headless initialization and loaded-document reset are explicit local policies; the vendor's exact reset lifecycle remains untraced. A GUI then publishes its actual viewport without shifting that initial point. Standalone CLI/MCP retains the document extent as its deterministic view unless a future explicit view API is added.
6. Current document bounds remain a separate local validation limit. An import point may be inside the visible viewport yet place a rectangle outside the editable document; reject it atomically rather than silently clamp/scale it. Native off-document behavior is outside this model's present supported extent. A future wider canvas does not require a different parser.

The vendor uses visible bounds after its own UI margins and pan/zoom transforms. Lasercraft publishes its own actual rendered viewport; UI margins/camera behavior still differ. Tests establish the same inclusive advance/wrap algorithm, not complete Studio pan/zoom or lifecycle parity. No hidden constant300 wrap, arbitrary fixed295% zoom or copied reference geometry is permitted.

Required placement regressions:150→154→Undo→158; return current point while advanced point wraps; advanced point exactly on each boundary does not wrap; view updates preserve next point and do not change revision/history; stale document view publication rejected; failure preserves placement; reset/legacy extent headless policy; attached adapters use the same owner's view and placement.

## GUI and final acceptance

Visible Import action and Ctrl+I open a native local file chooser. Capture document ID/revision on opening, allow one chooser at a time, poll without blocking the GUI and apply the chosen file using those original guards. Cancel and errors preserve document, selection, history, dirty state and Vector state. Terminate/reap an outstanding chooser when the owner closes. The coordinator is implementing a bounded asynchronous kdialog helper; document that runtime dependency. No picker or network refresh occurs automatically.

Tests must cover one history step/selection, characterized repeated-import and Undo/reset placement, invalid/stale atomicity, ID/bounds limits, actual CLI/MCP shared imports, GUI rail/Ctrl+I chooser selection and Cancel/stale-dialog cases, imported width editing and Undo. Parser review has independently passed eight targeted tests and additional malformed-XML probes. Controller, adapters and GUI still require their own tests and pointer smoke before implementation acceptance. Run targeted tests, fmt/strict Clippy, then integrated pointer smoke. No device, native planner, cached vendor preview or processing operation belongs to this slice. Paths/groups/curves/other units and full style fidelity remain later compatibility packets.
