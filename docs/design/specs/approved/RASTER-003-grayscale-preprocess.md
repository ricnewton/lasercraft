# RASTER-003: Bounded grayscale preprocessing

Approved by coordinator, 10 October 2026. Add an independently authored pure Rust grayscale upscale/identity preprocessor, qualified against two retained native pixel fixtures. No vendor code, native invocation, model migration, device operation or complete raster-job claim. This follows retained artwork RASTER-001 and scan kernel RASTER-002 toward the shared local Engrave workflow; RGB conversion, downscaling and other image modes remain explicit work.

Evidence: JOB-013 preprocessing, prior resize candidates, JOB-016 discriminator, and dimension static trace. The original two JOB-013-fit candidates both failed JOB-016. The revised independent vertical-border rule plus horizontal-drop4 matches all2,700 JOB-013 and3,600 JOB-016 output pixels. This establishes two complete software-output matches, not a native library identity or universal resize equivalence.

## Ownership and API

One worker owns `app/src/raster_preprocess.rs` and `app/tests/raster_preprocess.rs`; root owns `lib.rs`. No new dependency, decoder, source asset store or persistence field. Reuse the private, validated `RasterAsset` from `raster.rs`.

```rust
pub enum RasterPreprocessPolicy { Grayscale11BitDrop4VerticalFraction }
pub enum RasterPreprocessError {
    InvalidDimensions, UnsupportedColor, UnsupportedDownscale,
    Arithmetic, ResourceLimit,
}
pub struct ProcessedGrayscale { /* private validated metadata and row-major bytes */ }
pub fn target_dimensions(width_mm: f64, height_mm: f64)
    -> Result<(u32, u32), RasterPreprocessError>;
pub fn preprocess_grayscale(
    asset: &RasterAsset, target_width: u32, target_height: u32,
) -> Result<ProcessedGrayscale, RasterPreprocessError>;
```

Result accessors: `dimensions() -> (u32,u32)`, `pixels() -> &[u8]`, `source_asset_sha256() -> &str`, `source_rgba_sha256() -> &str`, `pixel_sha256() -> &str`, `policy() -> RasterPreprocessPolicy`. Source encoded-asset and decoded-RGBA identity stay distinct; output hash covers exactly row-major grayscale bytes, not any PNG encoding. No public arbitrary-pixel constructor or Deserialize. Debug exposes metadata only; no default pixel dump. Fixed typed errors with actionable, bounded messages. No Serialize requirement for this local kernel.

The function accepts only opaque pixels with equal R/G/B channels. Grayscale8/opaque-grayalpha/indexed/RGB PNG encodings already admitted by RasterAsset are all eligible if their actual decoded channels meet that condition. Do not infer grayscale from filename or model flag. Reject colored pixels explicitly, without luminance conversion. Source asset bytes/dimensions/retained transforms remain untouched.

Target width and height must each be at least their corresponding source dimension: both-axis identity and one-axis identity/upscale are supported local generalizations. Reject any downscaled axis with UnsupportedDownscale. These restrictions are processing admission only: colored/high-resolution/downscaled artwork remains editable and persistable through RASTER-001.

## Dimension boundary

`target_dimensions` supports the existing fixed60lines/cm profile. For each finite positive physical extent, calculate `(extent_mm * 60.0) / 10.0` in that order. Let n=floor(value); choose n+1 only when value−n >0.1, otherwise n; then enforce at least1. This follows the traced dimension branch and observed60×45 /60×60 targets. Do not replace it with unconditional ceil/round, and do not force Studio's incidental export rounding into retained model bounds. Floating threshold-edge behavior outside the fixtures is a stated local f64 policy.

Reject nonfinite/zero/negative extents. Check arithmetic overflow and target limits before any float-to-integer cast; no saturating cast as admission. The helper knows no source dimensions, so downscale admission remains in preprocess_grayscale. It changes neither physical size nor scan pitch; RASTER-002 separately states its DPI-pitch policy.

## Independent pixel algorithm

Use the same operation order as the published JOB-016 comparison helper. Fixed coefficient scale Q=2048. For destination index i, source length n and target length N, calculate f64 `c = (i + 0.5) * n / N - 0.5`.

- Horizontal axis: clamp c to `[0,n−1]` **before** floor/fraction construction. Let a=floor(c); source indices are independently clamped a and a+1. Quantize `(c−a)*2048` with nearest, ties-to-even to get coefficient A; complementary coefficient is2048−A.
- Vertical axis: do **not** clamp c before floor/fraction construction. Let b=floor(c); independently clamp b and b+1 to valid source indices. Quantize the retained fraction with the same ties-to-even rule to get B; complementary coefficient is2048−B.
- For source neighbors p00/p01/p10/p11, compute integer H0=p00×(2048−A)+p01×A and H1=p10×(2048−A)+p11×A. Shift each right4 before vertical multiplication. Compute T0=((H0>>4)×(2048−B))>>16 and T1=((H1>>4)×B)>>16 separately. Output `(T0+T1+2)>>2`.

Use sufficiently wide unsigned arithmetic with proved bounds (u64 is simple); never reorder shifts/products into an algebraically similar floating bilinear implementation. All source indices are bounded before access. Coefficients must be within0..2048 and output within0..255; invariant failures return Arithmetic rather than silently clamp. At vertical borders coincident source rows still use the retained fraction, so truncation can vary along a border. Do not optimize coincident rows into a copy or bypass that arithmetic. Identity-size input should reproduce source gray bytes through the same rule.

The selected f64 coordinate, ties-to-even coefficient and horizontal-clamp choices are explicit **local policy**. Current fixtures do not distinguish every f32/tie/horizontal-border variant. Do not claim grayscale coefficients, alpha compositing, downscale, other filters/dither, native library version or broad raster parity from these matches.

## Resource and state boundary

Target dimensions1..8192 each; checked target product≤4,194,304 grayscale bytes. Apply these limits before tables/output allocation. RasterAsset already bounds source RGBA; defensively check expected source byte length and descriptor dimensions before reading. Scan source channels without first copying them into a second grayscale image. Axis tables are at most8192entries each; allocate one bounded output Vec, with no full-size intermediates or global cache. Source RGBA and this output may coexist; derive one object at a time in later job integration.

No PNG encoding, filesystem access, CPU subprocess, network, GUI texture or document/controller mutation. Immutable source can be borrowed; the result need not retain an Arc to it. Hash the result after calculation using the existing SHA256 implementation. Failure changes no source/history/selection/prepared state. Later mixed-document preparation must reject the whole plan for unsupported color/downscale or limits, not export vectors alone.

## Independent acceptance

1. Decode public UI-019 opaque-asymmetric.png through production RasterAsset; resize to60×45. Compare **every byte** against public JOB-013 derived.png decoded in test infrastructure and pin L hash `7478109c086effa7f39ba68f99366eb00359861127a515e0319577df10efcd91`. Verify source RGBA unchanged.
2. Decode public JOB-016 input.png; resize to60×60. Compare all3,600 bytes against its derived.png and pin L hash `ad4990c9dd3257a8640233fe838e1cb61765ce274a0f744edd3db2b593bcc09e`. Include independently calculated top/bottom border values from the public helper and the earlier candidate mismatch coordinates, so restoring the old pre-fraction vertical clamp fails visibly. Expected output is comparator-only, never a generation input/cache.
3. Tiny authored grayscale cases: identity dimensions,1×1 constant upscale, one-axis identity, rectangular upscale, first/last neighbor indexing, and coefficient/shift arithmetic at explicit ties. These are local mathematical policy tests, not additional native observations. Verify exact output length/hash and metadata-only Debug.
4. Reject unequal RGB, any downscaled axis, zero/overlarge/product-overflow targets and nonfinite/nonpositive physical extents before large allocation. Test dimension rule floor-versus-ceil threshold and minimum1 separately, with documented f64 edge expectations. At-cap output admission may use a constant source; over-cap must fail without allocating the requested image.
5. Composition test passes independently processed JOB-013 pixels into RASTER-002 using sanitized JOB-014 parameters and compares the known motion body. This joins two independent kernels without enabling job envelopes or removing current controller Bitmap guards. All existing asset/project/vector/Text/curve tests remain unchanged.

After approval, implement this pure module while manual-distance bitmap envelope evidence is collected. The next integration contract joins retained asset → processed grayscale → typed scan → bitmap per-pass envelopes → shared prepared playback/export, retaining separate policy/verification labels and rejecting unsupported source/context branches. No GUI-only preprocessing path is acceptable.
