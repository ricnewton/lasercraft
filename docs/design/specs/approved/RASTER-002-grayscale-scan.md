# RASTER-002: Pure processed-grayscale scan kernel

Approved by coordinator, 10 October 2026. Implement only an independent Rust processed-gray input → typed scan-record kernel and bounded diagnostic serializer. No preprocessing, model migration, controller/UI action, complete job envelope, device transport or physical operation is included. This is an implementation step toward the full retained-bitmap Engrave workflow, not completion of raster or Studio parity.

Evidence: JOB-014 reconstruction and JOB-015 discriminator. JOB-014 has two identical 791-line passes; JOB-015 has one 26-line pass. Both are reproduced from source pixels/numeric parameters, independently of observed output. JOB-015 selects emitted-row direction alternation, threshold253, direct floor power and classified-gray run coalescing from the tested hypotheses. Pitch provenance remains equivalent. General rounding, other scan modes/densities, RGB conversion and physical acceptance remain unqualified.

## Owned module and frozen API

One worker owns `app/src/raster_scan.rs` and `app/tests/raster_scan.rs`; root owns the `lib.rs` export. Do not edit processing/job/model/controller in this packet. No additional dependency is needed.

```rust
pub struct RasterScanParameters {
    pub origin_mm: Point,
    pub translation: PlanarTranslation,
    pub maximum_power_s: f64,
    pub feed_mm_min: f64,
    pub passes: u8,
}
pub enum RasterMoveKind { Rapid, Linear }
pub enum RasterAxes { X, Y, XY }
pub enum RasterScanPhase { Approach, Entry, GrayRun, Departure, RowChange, Reposition }
pub enum RasterScanRecord {
    Initialize { feed_mm_min: f64, power_s: u16 },
    Move {
        kind: RasterMoveKind,
        destination_mm: Point,
        axes: RasterAxes,
        power_s: Option<u16>,
        row_index: u32,
        phase: RasterScanPhase,
    },
}
pub enum RasterScanPolicy { GrayscaleZMode60DpiPitch }
pub enum RasterScanError {
    InvalidDimensions, InvalidSettings, InvalidTranslation,
    Arithmetic, ResourceLimit, EmptyRaster,
}
pub struct RasterScanPlan { /* private validated parameters, dimensions and records */ }
pub fn compile_grayscale_scan(
    pixels: &[u8], width: u32, height: u32, parameters: RasterScanParameters,
) -> Result<RasterScanPlan, RasterScanError>;
pub fn format_scan_pass(plan: &RasterScanPlan) -> Result<String, RasterScanError>;
```

`Point` and `PlanarTranslation` are existing shared types. Parameters are Copy; records Clone/PartialEq/Debug. Plan has read-only accessors `parameters() -> RasterScanParameters`, `dimensions() -> (u32,u32)`, `records() -> &[RasterScanRecord]`, `policy() -> RasterScanPolicy`, `pitch_mm() -> f64`, `overscan_mm() -> f64`, `active_row_count() -> u32`, `expanded_record_count() -> usize`. Plan records describe **one complete pass**, including its initializer. Consumers repeat the same slice `passes` times; they may not alternate direction between passes. No arbitrary record constructor or Deserialize for the validated plan. Errors have fixed bounded messages; no pixels or source paths in diagnostics. No Serialize implementation is required in this pure local packet.

Input is tightly packed row-major top-to-bottom grayscale8, exactly width×height bytes. It is already processed data; no PNG decode, resize, threshold-to-binary conversion or color conversion occurs. `origin_mm` is the already-resolved source element origin. This kernel does not reproduce save/export rounding. Subtract `translation.x_offset_mm/y_offset_mm` as existing vector compilers do. DocumentCoordinates provenance requires zero offsets. `maximum_power_s` is **command-scale maximum**, not GUI percent: observed10 and37 are fixture inputs. Feed is already mm/min, observed4800. Future adapters must resolve UI normalization separately.

## Explicit policy and algorithm

`GrayscaleZMode60DpiPitch` chooses fixed density60 lines/cm, DPI152.4 and pitch `25.4 / 152.4` mm on both axes, with fixed10mm overscan. Choosing DPI instead of physical extent is a local selection between unresolved equivalent hypotheses, not an inference that native always uses DPI. The API intentionally has no physical extent/DPI argument that would conceal this choice. General dimensions and admitted settings use this documented local algorithm; only the two fixture outputs are exact reference comparisons.

1. Classify bytes253..255 as white255; bytes0..252 retain their value. A row is blank only when all its classified values are255. Skip blank rows without advancing emitted-row parity. Do not classify rows by whether their resulting S values are positive.
2. For each admitted row, crop to its first/last nonwhite pixel indices `[lo,hi]`. Keep all classified values between them, including internal white gaps. Coalesce maximal adjacent runs of the **classified gray value**, not equal command power. Thus gray252 and white255 remain separate runs even when both produce S0.
3. First emitted row travels left-to-right; alternate by emitted row count. Y is translated originY + source row index×pitch. X coordinates are pixel boundaries, not centers. Left-to-right starts at `lo`; right-to-left starts at `hi+1`. Every boundary X is translated originX + boundary index×pitch.
4. Begin each pass with `Initialize{feed, power_s:0}`. First row has a G0 XY approach10mm before its cropped start, then a linear X entry. Later rows first emit linear Y at the previous departure X, then a linear X reposition only if the **unquantized** old departure and new approach differ, then linear X entry. Row change/reposition/entry occur with modal S0.
5. Traverse gray runs in travel order. Emit one linear X endpoint per run, carrying `floor((255-gray)*maximum_power_s/255)` on the **incoming segment**. Emit an S word only if this integer differs from current modal S; update modal S after the record. Power range remains0..1000 under input admission.
6. Depart10mm beyond the last cropped boundary with linear X and set S0 only when necessary. Preserve that departure and the next row's reposition; do not clamp overscan to artwork/page bounds. Entirely weak nonwhite rows survive even when all their motion is S0.

Every Move stores full quantized destination XY, even when its emitted axes are X or Y only. RowChange belongs to the new source row; every other row phase carries that same row's index. Initializer has no row or position. Preserve all records prescribed above after coordinate quantization, including stationary endpoints and power-only changes. No generic point deduplication, motion coalescing or optimization is allowed.

## Precision, bounds and failure behavior

Use f64 arithmetic in the stated operation order. Compute base by subtracting translation once, then `base + integer_index * pitch`; compute overscan from the unquantized start/departure. Quantize final coordinates using the existing `score::quantize` behavior (Rust fixed-three-decimal formatting and parse, normalized negative zero), not an independently chosen rounding function. `format_scan_pass` emits XY with exactly three decimals, including trailing zeroes, command S as an integer and F with existing `plain_decimal`; LF after every line. Word order: initializer `G1F…S0`, first approach `G0X…Y…`, later individual X/Y lines, optional S after the axis word. No spaces, comments, setup/tail, Z or arbitrary raw text. This formatting is reference-tested for these fixtures; unobserved floating ties are an explicit local policy.

Validate all input before output allocation: nonzero width/height each≤8192; checked product≤4,194,304; exact pixel length; finite origin and translation; finite maximum_power_s within0..1000; finite positive feed; passes1..10. These ranges are local resource/settings policy, not asserted device limits. Validate all X/Y pixel boundaries and overscan extrema remain finite and representably ordered; after quantization, successive pixel boundaries must still strictly increase. Reject catastrophic-origin cancellation/collapsed pitch with Arithmetic. Intentional stationary records caused by entry/reposition equality are different and are retained.

Return EmptyRaster for an all-white image before producing a plan. This is an explicit local first-slice policy, not a native observation. A nonwhite image at maximum power0 remains a valid motion plan; do not substitute all-white behavior.

Use a two-pass count/build scan (or equivalent checked incremental admission) so runs, row phases and repeated record counts are checked before reserving/building large vectors. Cap **expanded** record count, including each repeated initializer, at262,144. Keep one pass only in memory. Cap serialized repeated body bytes at16MiB, checked without allocating all repeated bodies; `format_scan_pass` returns just one pass. A bounded counter/writer must include every axis, feed and S word before final string allocation. The later job builder will independently budget envelopes/tails and playback records; this kernel limit is not a promise the complete job fits. No source copying or permanent cache is needed.

## Required independent acceptance

- Decode public JOB-013 derived.png in test infrastructure; compile JOB-014 sanitized numeric inputs. Compare the entire first-pass body exactly and prove repeat count2 produces the two observed identical bodies. Compare every row/phase and modal S/F against independently decoded records, not just a hash.
- Decode JOB-015 processed-input.png and sanitized inputs; compare all26 lines and body hash `d182554f030e4a1ac61a6107e51b58213fc628765ef8ba5f3ec0fffc5b239c4c`. Assert source rows0/2/3/4 alternate left/right/left/right, gray6 yieldsS36, internal253/254/255 coalesce, neighboring252 remains distinct and weak row4 retains its motion with modal S0. Inputs are command power37, not GUI37%.
- Independent tiny cases verify single pixel, blank prefix/interior/suffix rows, opposite-direction run endpoints, equal-S/different-gray runs, power0 and1000, noninteger admitted power as local arithmetic policy, negative translated coordinates, repeated initializer and per-record row attribution.
- Test invalid lengths/zero dimensions/overflow/nonfinite/invalid provenance/passes and near-limit count/byte admission. Check huge-origin loss/collapsed pixel pitch rejects before allocating records. Preserve stationary records with S changes; do not silently repair invalid numeric input.
- Regression gates: unchanged existing vector/Text/curve compiler/job/playback tests. Kernel has no filesystem/network/device calls, document mutation or GUI-only behavior. No captured G-code/pixel arrays embedded as generated outputs and no vendor algorithm execution.

With this contract approved, one worker can implement the pure kernel while preprocessing discrimination and bitmap envelope/manual-distance tracing continue. Shared Process/export/playback integration is a following approved packet; no current Bitmap rejection should be removed by this module alone.
