# JOB-008: independent offline planar job assembly

Approved for offline implementation, 10 October 2026. Reviewed by Astra and the root coordinator; implementation acceptance remains subject to the checks below. Based on the setup derivation, native job boundary, existing JOB-001–006 motion oracles and [normalized setup fixture](../../../../tests/fixtures/specs/draft/fixtures/JOB-008/neutral-planar-setup.json). This packet constructs full local job text with explicit setup context. It adds no upload, cutter command, live-state inference or GUI Process enablement. It does not establish device acceptance or a generally identical native motion sequence.

## API and ownership

Implement in `app/src/job.rs`, exported by `lib.rs`, with integration tests in `app/tests/planar_job.rs`. Root retains ownership of any later controller/adapters/GUI integration. The pure builder accepts a document and context, validates them and calls the existing processing compiler internally:

```rust
pub fn prepare_planar_job(
    document: &Document,
    context: PlanarJobContext,
) -> Result<PreparedPlanarJob, PlanarJobError>;

pub struct PlanarJobContext {
    pub profile: PlanarSetupProfile,
    pub material_category: MaterialCategory,
    pub translation: PlanarTranslation,
}
// snake_case serialized enum variants; strict unknown-field rejection.
pub enum PlanarSetupProfile { M1Ultra20WNeutralOffline }
pub enum MaterialCategory { Wood, Plastic }

pub struct PreparedPlanarJob {
    pub context: PlanarJobContext,
    pub processing: ProcessingDocumentPreview,
    pub gcode: String,
    pub machine_sequence_verified: bool, // always false
    pub device_acceptance_verified: bool, // always false
}
```

Use normal derives consistent with current public types. This is the approved interface. Review clarification during implementation: job text uses compact formatting of typed compiled points, while the existing diagnostic preview string remains unchanged. Do not accept caller-supplied `motion_body`, arbitrary head/tail text or a deserialized processing preview as a trusted assembly input: the current preview types contain public strings that could otherwise become an arbitrary-command injection boundary. Deriving the preview internally also prevents mismatched power, passes and calibration metadata.

The named profile is an **explicit local fixture configuration**, not a discovered connected-machine profile. It fixes model ZH009/20 W, ordinary planar laser, no walk-border/print-cover/legacy air-assist/air-pump-V2/abnormal-shaking head slot, and accessory settings backpack75/AP2automatic500/duct3/large-purifier2/later-purifier50/deduction-classMD2. Return the selected profile in the result. Material category and translation have no hidden default. Supporting other configurations later requires separate typed variants/inputs; an unsupported profile must not silently become this one.

## Assembly rules

1. Validate the whole document/context and compile every supported object using current retained processing profiles, passes, geometry and approximation policy. Preserve the existing local document-order contract. Empty documents and any unsupported/invalid geometry fail atomically.
2. Derive one six-component deduction vector from **all document objects' effective active modes**. For MD2 Wood, Score is six ones and Cut six elevens. For Plastic, Score is `[1,1,1,194,1,1]`, Cut `[11,11,11,583,11,11]`. Take componentwise maximum. Current documents have no ignored-object field; all objects contribute. Future subset/exclusion support must define this context explicitly.
3. Generate the general head/tail from the selected profile. Generate each element head from its compiled normalized S power, the same deduction vector and explicit translation offset. The block metadata uses the supplied offset values unchanged, including their signs, while emitted geometry subtracts them. Canonical metadata axis order is x then y. `powerFactor` uses the characterized three-decimal JavaScript `Math.round(normalized_power_s / 1000 * 1000) / 1000` behavior for nonnegative power; do not accidentally use a language's ties-to-even rounding. Preserve plain finite decimal JSON and normalize negative zero.
4. Generate each element tail using the planar branch. Append **no shared accessory tail**: the installed M1 builder consumes only accessory `headCmd`.
5. Assemble UTF-8/LF text as general head, one additional LF, then each element's generated head + compact motion serialization from its typed compiled points/settings + generated tail, then general tail and one final additional LF. Preserve the compiler's numeric points, object order and pass semantics. Emit one G0 to the first point per pass, then G1 for successive points; append normalized S/F only on the first G1 of the first pass. Compact lexical form has no separating spaces (`G0X…Y…`, `G1X…Y…S…F…`), shortest plain finite decimals with normalized zero, and one LF per line. Existing preview `motion_body` is diagnostic spaced/fixed-three-decimal text and remains unchanged in returned `processing`; do not append or parse it as the job serializer. Do not add connecting cutting segments, reorder objects, duplicate passes, or rewrite the existing motion quantizer. This separator policy was independently checked against retained JOB-004 (1,254 bytes), JOB-005 (665 bytes) and JOB-006 (10,540 bytes), consuming the known element blocks around each retained motion section. It does not assert independent reproduction of those motion bytes.
6. Keep `processing` metadata unchanged, including local order, explicit translation provenance and per-curve approximation bounds. Both verification flags remain false for every successful result, including fixtures whose setup text matches exactly. A complete text payload is not a qualified machine job.

Use checked byte accounting before allocating the final output. Local cap: 16 MiB UTF-8 G-code, aligned with JOB-007's task input cap; this is not a claimed cutter limit. Reuse stricter existing compiler/document limits. Reject an over-cap result with a typed `OutputTooLarge`, never truncate. Other stable error categories should distinguish invalid context, empty document and delegated processing failure without embedding source text. No filesystem, clock, randomness, network or device dependencies.

## Independent evidence and acceptance

The normalized JSON records the explicit selected context and SHA-256/byte length of the retained general/element blocks for JOB-004 (two elements), JOB-005 (one), and JOB-006 (two). These are expected hashes extracted from retained artifacts, not hashes computed from the new implementation under test. It includes no raw vendor JavaScript, account data or device identity.

Run the original independent reconstruction:

```sh
cargo run -p lasercraft-verification --bin setup-fixture-check
```

With the three existing private manifest files available, the coordinator can additionally verify exact strings and source hashes:

```sh
cargo run -p lasercraft-verification --bin setup-fixture-check -- --manifest-dir target/reference-manifests
```

Both modes passed for three cases/five element heads and tails at approval. The private filenames expected by this optional check are documented in the script. The earlier scratch check remains `/tmp/verify-job-setup.py`; the permanent verifier is an original independent reconstruction and never evaluates installed code.

Implementation acceptance:

- Match every normalized setup block's expected hash and length. Compare at least one straight-vector full job against its retained native output, including separators; report preexisting coordinate differences explicitly instead of broad tolerances.
- Test Score-only/mixed modes, Wood/Plastic and both object orders: all element heads share the correct whole-document deduction. Changing one object's power changes its block factor and motion S, not another object's settings.
- Test nontrivial explicit offsets and factor rounding at half steps. No implicit29 offset and no duplicate application of the offset.
- Test existing multipass/open/closed/curved documents. Passes remain object-contiguous and each object receives one setup/tail pair. Preserve the documented JOB-002 and JOB-006 numerical/order differences; do not claim exact full-native parity for those cases.
- Test invalid document/context/translation, empty input and checked output-limit failure. Failures expose no partial job. Existing document/history/selection remain unchanged.
- Parse the generated block metadata independently. Verify no accessory shutdown block or extra commands are appended, and both qualification flags remain false.
- JOB-007 may accept the resulting bytes in a later explicit packaging composition. Do not automatically package, save, transmit or enable hardware controls from this pure builder.

Implementation proceeds entirely on the host under this approved scope. Accessory alternate-state observations and upload qualification are separate tasks, not excuses to copy opaque cached headers or delay this bounded useful assembly layer.
