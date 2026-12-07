# JOB-010: explicit manual distance in offline planar preparation

Approved bounded implementation contract, 10 October 2026, root coordinator and Astra. Extends [JOB-008](JOB-008-planar-job-assembly.md) and [JOB-009](JOB-009-shared-job-preparation-export.md) using the manual-distance trace and retained native comparison and [normalized fixture](../../../../tests/fixtures/specs/draft/fixtures/JOB-010/manual-distance.json). This packet changes typed preparation and shared automation; the ordinary Process UI follows as a separate reviewed slice.

## Input and compatibility

Add exactly this field to `PlanarJobContext`:

```rust
#[serde(default, skip_serializing_if = "Option::is_none")]
pub manual_distance_mm: Option<f64>,
```

The canonical public JSON key is **`manual_distance_mm`**. Omitted and null both decode as `None` and preserve all earlier neutral preparation bytes and summary context serialization. `Some` must be finite and in the inclusive range 0–33 mm. Reject invalid input before compilation or filesystem work. Continue rejecting unknown context fields. This numeric range comes from the planar reference control; rounding and treatment of arbitrary fractional values below are local policies.

Keep the existing explicit neutral offline profile, material category and XY translation. “Neutral” continues to mean no defocus, cutting-drop/sinking or other unsupported setup modifiers; an optional manually supplied distance is now represented independently. It is not a measured value, a validated physical setup or a change to the document format. Do not infer the value from the connected device or populate a hidden default. An eventual normal GUI Process entrance requires a present manual value, while existing diagnostic/automation callers may still explicitly use the neutral `None` path.

## Typed serialization

For `None`, emit exactly the existing text. For `Some(distance)`, after each element head and before its existing complete pass loop, emit:

1. A compact `G0X...Y...` using that item's first **already quantized typed emitted point**, with the existing compact XY number formatter.
2. `G0Z` followed by the distance formatted to exactly three fractional decimal places and a newline.

Normalize negative zero to `0.000`. Fixed-three-decimal formatting and the host language's rounding for other values are explicit local serializer policy; the fixture proves the native `10.000` case, not arbitrary midpoint rounding parity. Preserve the accepted context value in the result rather than silently rewriting it to its formatted approximation.

Then append the existing motion generated from typed points/settings/passes. In particular, its first `G0` remains, so the result is **XY start → Z → XY start → cuts**. The new preamble appears once per element, not once per pass. Existing first-feed S/F placement, object order, repeated passes, setup blocks and general Z-reset words remain intact. Continue counting every added byte against the existing checked 16 MiB cap before appending. Do not parse or accept caller-provided G-code, change the two-dimensional processing preview, add a Z toolpath simulator or emit modifier commands.

`prepare_job` and both `export_job_file` formats accept the extended explicit context through their existing shared controller. Summary contains the accepted context. Existing attached document/revision guards, no-history/read-only document behavior, atomic export and small IPC payload caps remain unchanged. MCP's context schema exposes an optional number-or-null with minimum 0 and maximum 33, describes its manual/offline meaning, and preserves `additionalProperties:false`.

## Evidence and acceptance

The retained ordinary Process artifact is 1,310 bytes, SHA-256 `c80596a4860539d635387d22e4f32365dc02456bef91cb225cd696580f26b6e2`. It has a two-pass Score L and two-pass Cut rectangle, each `z:10`. All setup strings match JOB-004. Removing just the two added 28-byte preambles reconstructs JOB-004 exactly: 1,254 bytes, SHA-256 `2cb2f6b72fda22020dae73e7bc922b1b0ea86ca5734ee3aab5504ce62833896a`.

Required checks:

- Reconstruct the mixed JOB-004 document/context with manual distance 10 and compare complete prepared bytes/hash and both normalized motion bodies to JOB-010. Assert exactly one new Z preamble per element despite two passes.
- Omitted/null distance preserves all previous exact native and neutral tests. Typed `None` summaries omit the new key.
- Test 0, negative zero, 33 and an ordinary fractional value under the declared local formatting policy; reject negative, above-range, nonfinite typed values and malformed/unknown JSON inputs.
- Exercise open, closed and retained-curve typed items to ensure preambles use the first emitted point and do not alter XY processing output, bounds or pass counts. Only the JOB-010 L/rectangle case has exact new native-byte qualification.
- Attached CLI/MCP preparation/export sees the same explicit context and bytes; changing distance changes the digest without changing document metadata/history. Invalid or stale input preserves an existing export target. Both G-code and archive export include the prepared distance bytes.

Machine-sequence and device-acceptance flags remain false. No upload, framing, automatic measurement, physical motion, device request or further native generation is part of implementation or tests.

## Ownership

Sol owns `job.rs` and focused planar-job tests. Root owns context literals, automation/MCP schemas and attached integration tests. Astra owns contract/evidence and independent review. Existing raw artifacts are read-only evidence; root owns archival and commits.
