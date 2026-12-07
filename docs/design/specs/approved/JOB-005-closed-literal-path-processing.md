# JOB-005: closed literal Path processing preview

**Approved bounded implementation contract, 10 October 2026.** Astra independently parsed the retained original triangle SVG, manifest and all eight native XY moves from the coordinator's single offline call. This extends the process-aware preview only. It authorizes no device or native-generation action and makes no complete-machine-job claim.

## Independent observation

The prepared SVG triangle has vertices approximately(122.5,160)→(152.5,160)→(137.5,185) and an explicit Z closure. Its manifest specifies neutral Cut, power30, feed960, repeat2, with transform X=sourceX−29 and Y=sourceY. The actual SVG coordinates retain small floating-point residuals; the exact bytes, rather than these rounded display values, were used for review.

The native body has two identical four-move passes:

```text
G0 X93.5 Y160
G1 X123.5 Y160 S30 F960
G1 X108.5 Y185
G1 X93.5 Y160
G0 X93.5 Y160
G1 X123.5 Y160
G1 X108.5 Y185
G1 X93.5 Y160
```

Every native coordinate equals round3(prepared SVG X−29,Y). The explicit closing edge is retained, as are the first vertex and source winding in this sample. Only the first cut of the first pass has explicit S/F; passes are contiguous. The separate final return-to-origin command is outside this body. No general native ordering, start-point optimization, nested-contour ordering or winding rule is inferred.

Reviewed private-artifact SHA-256:

- SVG: `f5e2372f0e3548a27fe0894b18fc93516a19735c29827667f642f3c241439d77`.
- G-code: `dcd82744cc4190dc2d045f5fd4fe0e1c3aa4bb67eec3b04c10fb2e2566a21d8c`.
- Manifest: `9037fa5246326be3bd11acb2d8202a5dce8ebb462cbd4a184b20a3611c75b25d`.

The independently extracted [JOB-005 fixture](../../../../tests/fixtures/specs/draft/fixtures/JOB-005/triangle-cut-repeat.json), SHA-256 `21ff46cdcab7143afd8b4d66f45cb77374414dbcedc5e61a56d8e081f96a92af`, and research note are reviewed. Astra compared the fixture's full-precision SVG vertices, all eight line-indexed native records, explicit S/F, raw/rounded residuals and contour length against the retained raw files. The comparison passed. Use this fixture in acceptance rather than only hand-written expected points. This contract resolves UI-010's provisional closed-contour compiler gate; its other import/grouping boundaries remain unchanged.

## Minimal implementation and compatibility

Keep Shape::Path and all public diagnostic output types unchanged. A closed literal contour is encoded as ordered points with the first point repeated exactly at the end. Do not snap near endpoints, infer Z from a tolerance, append a closing edge to an open Path, simplify segments, choose another start or reverse winding.

Factor the current private implementation behind `compile_score_path` with an internal closed-path policy. Add a crate-private processing-path entrypoint that admits exact closure. The public `compile_score_path` remains open-only and returns its existing UnsupportedClosedPath error for closed input. `compile_score_document` and existing one-pass rectangle diagnostics keep their behavior and schemas. `compile_processing_document` uses the new internal entrypoint; no new public action or output wrapper is needed.

For a closed Path require at least four stored points, including the repeated first point, and at least three distinct source vertices. Retain MAX_POINTS including the final repeated endpoint, nonzero ID, finite/nonnegative geometry and existing settings/translation/range checks. Validate every consecutive quantized edge, including the explicit closing edge; reject zero-length edges and fewer than three distinct quantized vertices. Existing typed invalid-geometry/collapsed-segment errors are sufficient. All failure remains all-or-nothing for the complete document preview.

Open Path behavior remains exactly as before. Source points returned in ProcessingItem preserve the complete original repeated-endpoint list. `emitted_points` contains one quantized contour, including its closing endpoint once. Existing output size bounds apply to both bodies and final serialization.

The JOB-004 replay loop already emits one G0 at each pass start and G1 for every remaining point, with S/F only on the first cut of the first pass for that object. Reuse it unchanged. Outline length includes the closing cut; processing length multiplies that outline by passes. Do not add G0 travel, another closure, inter-object connections or group-dependent traversal.

The same literal closed geometry is available to Score and Cut under the existing neutral-modifier preview policy, with pass counts1–10. Only the retained Cut triangle with two passes is independently measured here; Score, other polygons and pass counts are explicit local generalizations of this literal-outline policy. Output continues to say local document order, object-contiguous same-direction repeats, and machine_sequence_verified=false. A group is presentation/persistence structure, not an extra motion object.

## Acceptance and ownership

Root owns `score.rs` private factoring, `processing.rs` use and focused compiler tests; the core worker continues UI-010 parser/model/controller work. Coordinate shared constructors/test changes. No parser or legacy migration change is required by JOB-005 itself.

Required tests:

1. Independently extracted JOB-005 fixture: all eight move coordinates and opcodes match, source first vertex/winding is retained, S30/F960 occurs only at the first cut, and exact repeated lengths exclude G0. Compare semantic tokens, not whitespace formatting.
2. Public open-only path diagnostic and legacy Score aggregate still reject the same closed Path; rectangle and existing open-path fixture outputs remain unchanged.
3. Mixed rectangle/open/closed processing resolves per-leaf profiles and passes, preserves local order and produces separate contours with no extra closure or connector.
4. Closed contours with fewer than three distinct source/quantized vertices, a collapsed closing edge, consecutive duplicates, nonfinite/range-invalid coordinates or overflow fail atomically. Boundary MAX_POINTS and body/final output limits remain enforced.
5. Literal reversed or shifted starting vertices remain in their supplied order as a local policy test, not a native-optimizer claim. Near-closed but unequal endpoints remain open under the established compiler behavior.

Root's integrated UI-010 journey must then show the imported grouped design becoming a complete process preview, with the triangle closed exactly once per pass, per-leaf settings preserved after Ungroup/save/reopen, and attached edits invalidating stale previews. No hardware action is needed for these acceptance checks.
