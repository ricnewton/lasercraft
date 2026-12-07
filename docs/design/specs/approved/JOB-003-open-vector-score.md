# JOB-003: straight open Vector Score

**Approved bounded implementation contract, 10 October 2026.** Coordinator `/root` reported the retained five vector motion records from the single guarded offline generation; Astra `/root/astra_planner` reviewed the probe, published normalized oracle and coordinate arithmetic, and matched this boundary to UI-009/010 and existing JOB-001/002. The research note and [JOB-003 fixture](../../../../tests/fixtures/specs/draft/fixtures/JOB-003/open-vector-score.json) establish this sampled motion; they do not establish a universal native rounding or traversal rule. Scope is completed straight open Paths, alongside existing rectangles, stored Score power/speed and one pass. No general curve planner, native-order optimizer, setup serializer or hardware execution.

## Observed facts

The root-owned offline experiment used a saved/reopened synthetic open L with custom2%/30mm/s/pass1 and a separate horizontal line at baseline1%/20mm/s/pass1. Their reference canvas objects were PATH, `isClosePath=false`, `isFill=false`; L had M→L→L and the line M→L, neither with Z. The line had zero geometric height. Before generation, the preserved SVGs were inspected as open/no-Z/fill-none; its padded SVG height1 did not change the manifest's geometric height0.

The one native call returned code0,974 bytes, SHA-256 `a6ae6c82e41a7179dfe34dc46944cedfb42762831e3583b06e19edabffb5ef32`. Prepared and post-call manifest/SVG hashes matched (`comparable=true`). Native vector records were:

- L: G0(10.865,39.865), G1(70.846,39.865) with S20/F1800, G1(70.846,79.853). Exactly two edges, no closing edge.
- Line: G0(110.834,120.179), G1(150.821,120.179) with S10/F1200. Exactly one edge.
- Both follow source point direction in this case. The later G0X0Y0 is a separate machine-tail move, not an object edge and not part of this preview.

Do not interpret SVG viewBox padding as geometric width/height or invent implicit closure. These facts establish the observed paths and settings, not native traversal for every polyline. The published fixture (SHA-256 `925298b509db3cc84567f7b51c8ec1e6a269e5c869f6f17fbe0b63b2592d2cc7`) preserves both reopened canvas dPath vertices and actual prepared SVG vertices, which differ by sub-micron preprocessing shifts. All five native endpoints equal three-decimal rounding of SVG X−29/Y0, with every recorded rounded dx/dy exactly zero; the reopened dPath vertices independently produce the same five rounded endpoints. Raw signed residuals remain in the fixture. Assert these exact sampled deltas, not a blanket tolerance or a new general native precision rule. The separate JOB-002 rectangle +0.001 mm discrepancy remains unchanged.

## Exact pure API and compatibility boundary

Keep `ScorePreview`, its `ScoreRectangle` source, `[Point;5]` emitted points, `compile_score_rectangle`, and selected-rectangle diagnostic JSON unchanged.

Add `ScorePath { id:u64, points_mm:Vec<Point> }`, `ScorePathPreview` with the same settings/translation/normalized S/F/motion-body fields as ScorePreview but source ScorePath and emitted_points Vec<Point>, and:

`compile_score_path(&Shape, ScoreSettings, PlanarTranslation) -> Result<ScorePathPreview,ScoreError>`.

Require Shape::Path, nonzero ID, finite nonnegative source coordinates,2..MAX_POINTS points, no consecutive duplicate source points, and distinct first/last points. Reject an explicitly repeated closing endpoint with a clear typed unsupported-closed-path error; closing semantics are outside this revision. A valid horizontal or vertical open path is allowed; do not require positive bounding width AND height. Model/controller enforce document extent. Preserve source points/order, including collinear intermediate points; no simplification, smoothing or implicit closure. Arbitrary straight segment orientation and self-crossings are interpreted literally as a declared local polyline policy, not independently proven native optimization behavior.

Reuse JOB-001 settings/translation/finite arithmetic and deterministic three-decimal XY formatting. After quantization reject any consecutive coincident endpoints rather than silently dropping a short segment or returning a partial path. Do not apply rectangle width/height collapse validation to paths. First output G0 goes to the first point, then N−1 G1 lines; only the first G1 explicitly includes normalized S/F. LF/decimal/negative-zero policy remains identical to the rectangle compiler. No repeated start point unless it was present in input, which this open-only contract rejects.

For whole-design output, introduce `ScoreSource` as a serde-tagged enum with `kind:rectangle|path`. Rectangle variant retains flattened `id,x_mm,y_mm,width_mm,height_mm`; Path variant has `id,points_mm`. Provide `source.id()` for common consumers. Introduce `ScoreItem` with source ScoreSource and the existing common settings, translation, normalized_power_s, normalized_feed_f, emitted_points Vec<Point>, motion_body fields. Convert unchanged rectangle results into ScoreItem; convert new path results similarly. This is a deliberate extension of the aggregate response, not a change to selected-rectangle diagnostics.

`ScoreDocumentPreview.items` becomes Vec<ScoreItem>. Existing mode/order/unverified-machine-sequence/translation/outline-only total length remain. Dispatch each validated Shape to its concrete compiler, resolve its stored settings and preserve local document order. Any unsupported/invalid item fails the entire result; no dropped Path or partial success. Sum only consecutive emitted edges per item; no closing, origin or between-object travel for open paths. Preserve existing rectangle oracle results exactly, including the known JOB-002 residual.

## Document v4 and shared settings

Use explicit document version4 for Path Score assignments. The settings array wire shape stays `{shape_id,settings:{power_percent,speed_mm_s}}`; now assignments may reference an existing Rectangle or completed Path. Scope extension is explicit rather than silently changing v3's allowed assignment targets.

- Strict v1/v2 decode/migration remains geometry-preserving. Strict v3 decode must validate its old rectangle-only assignments before migrating to v4; reject a v3 Path assignment, unknown fields, duplicate IDs or invalid values. Preserve valid existing v3 assignments/geometry/extents. New documents/saves are v4.
- v4 validates unique existing shape IDs and settings with current finite/range rules. Baseline remains1%/20mm/s/pass1. No dangling assignments. Score settings can be stored against a model-valid Path; an unsupported closed-path compile still fails explicitly rather than silently altering it.
- Extend effective-settings lookup/setter to existing Paths. Existing no-op/history/selection/import-placement/device-cache guarantees remain. Creation/import defaults remain; geometry edits preserve settings, delete removes atomically and Undo restores.
- Exercise Vector history: setting edit Undo precedes Undo Done; Undo Done returns the existing draft state without orphan settings; Redo restores valid completed geometry/assignments in order. Discarding a reopened draft cannot resurrect a removed settings/geometry branch. No settings changes during an active unfinished Vector interaction.

## Controller, adapters and GUI

Root keeps the existing guarded `preview_score_document {translation}` action and stored `set_score_settings {id,settings}` actions, broadening their documented supported shapes. Selected rectangle diagnostic API is unchanged; no extra wrapper action is required for paths in this slice. Update strict v4 MCP document schema and legacy alternatives, kind-discriminated aggregate examples, descriptions and tool-count expectations only where actions actually change.

Show the same persisted Score power/speed editor for selected completed Vector and Rectangle. Preserve object/doc/revision-tagged buffers, Enter commit and stale-snapshot behavior. Use shared settings/controller; no GUI-only path defaults. Whole Preview renders each item's emitted segments independently: an L stays open and the horizontal line remains visible. Do not draw corner labels/closure/connector travel that implies native sequence. Summary uses supported object count rather than rectangle count. Existing source-tagged invalidation/recompile and read-only metadata guarantees remain; unsupported or unfinished paths fail visibly.

## Ownership and acceptance

Sol core owner: score.rs plus pure path/aggregate tests, model.rs/controller.rs for v4/settings semantics and focused persistence/history tests. Root integration owner: automation/session/MCP/main and live integration/GUI verification. Agree the exact types above before concurrent edits. Astra reviews core first and then final integration; the researcher has published the normalized JOB-003 oracle. Root owns commits and VM execution. No additional native/device call is required for this implementation.

Required acceptance:

1. Retained L/line fixture reopened dPath and prepared SVG vertices each compile to the five exact native endpoints, with every measured rounded delta asserted zero; independently assert forward open topology and explicit S/F. Never manufacture a closing move or use padded SVG bounds as geometry. Known native residuals must be named, not repaired by guessed rounding.
2. Synthetic diagonal, horizontal, vertical, multi-segment/collinear, reverse input direction, negative transformed coordinates, and point-cap cases exercise the declared local policy. Repeated closure, duplicate/quantized-collapsed segments, nonfinite/overflow inputs fail atomically. Legacy rectangle exact results and diagnostics remain unchanged.
3. v1/v2/v3→v4 migrations, strict rejection of illegal legacy Path assignments, v4 Path settings save/load/delete/Undo and interactive Done/point history retain consistent IDs/settings. No-op and stale mutation behavior remains unchanged.
4. Mixed rectangle+L+line whole-preview contains every intended edge once with stored per-object S/F and no connectors or implicit closure. Shared CLI/MCP agree; read-only/stale guarantees remain.
5. Actual GUI draws/finishes L and line, stores distinct settings, saves/reopens through the shared owner, previews all shapes, changes a Path via attached controller and checks invalidation/recompile/Undo. Verify zero-height selection/settings and existing Vector Done/Undo/Escape behavior.
6. Targeted tests, fmt, strict Clippy, integrated suite and actual GUI evidence pass. Complete SVG curves, closed-path workflow, node editing, native optimizer/precision equivalence and machine jobs remain separate parity work.
