# RASTER-005: Opaque grayscale downscale admission

Approved by coordinator, 10 October 2026. Extend the existing shared bitmap preparation workflow to bounded opaque equal-RGB downscaling using the unchanged RASTER-003 pixel policy. This supersedes the downscale rejection in [RASTER-003](RASTER-003-grayscale-preprocess.md) and [RASTER-004](RASTER-004-bitmap-job-integration.md), and nothing else. Full Studio/M1 Ultra feature and UI parity remains the goal; RGB, alpha and universal native resize equivalence are not claimed.

## Evidence

JOB019 ordinarily imports an opaque13×11 equal-RGB image, saves/reopens nominal width1mm with locked aspect and obtains a6×5 native result. The source-only published comparison was independently rerun byte-for-byte. All30 output pixels match the existing half-pixel/drop4 policy; decoded output SHA256 is `42579f0a94daf83a5f9e1c8228433d6df711fc4407756f6a12f35434bcdf24bb`. The no-drop variant also matches this fixture, while JOB016 independently selects drop4. Tested exact-overlap area, nearest and Pillow baselines fail.

This supports one complete noninteger two-axis grayscale downscale. Other positive bounded ratios and mixed-axis resize are explicit local generalizations of the same separable policy. Do not infer a native library, antialiasing guarantee, RGB-downscale composition or additional motion parity from this pixel observation.

## Production change and compatibility

Remove only `target_width < source_width || target_height < source_height` rejection in `raster_preprocess::preprocess_grayscale`. Keep:

- opaque equal-RGB channel admission;
- current f64 half-pixel coordinate order, horizontal clamp, retained vertical fraction, independent bounded source indices;
- Q2048 nearest/ties-even coefficients and existing integer drop4/product/shift order;
- immutable original encoded/RGBA asset, existing hashes and output metadata;
- all source/target dimension, pixel, arithmetic, allocation and job/playback caps;
- density60 target-dimension calculation and scan/envelope/manual-distance policy.

Targets may be smaller, equal or larger than source independently on each axis. No new API, model/project version, dependency, policy identifier or alternate GUI path. `UnsupportedDownscale` stays in the public error enum and existing higher-level mappings for compatibility; the current bounded grayscale preprocessor no longer emits it merely because a target axis is smaller. Do not rename unrelated errors or remove compatibility arms in this small slice.

Unequal RGB, nonopaque input and unsupported transforms remain rejected. The separate JOB018/020 color work does not widen this contract. A small grayscale image now prepares normally through the already shared Process, playback and export APIs without changing its retained size or pixels.

## Ownership

Backend worker owns only `app/src/raster_preprocess.rs`, `app/tests/raster_preprocess.rs` and `app/tests/raster_job.rs`. Root owns `raster_workflow.rs`, attached process tests, GUI verification, integration and documentation updates. No changes to scan, job assembly, model, controller or GUI production behavior are needed for this admission change. Report an unexpected required production change before broadening ownership.

## Acceptance

1. Decode public JOB019 `input.png` through production RasterAsset; process6×5; compare every byte against independently decoded native `derived.png` and its fixed L hash. Assert original source identity unchanged. Reference output is a comparator only.
2. Keep exact JOB0132700/JOB0163600 pixel and JOB014/JOB017 full-job hash regressions unchanged. There is no algorithm change to justify new expected values.
3. Add small local arithmetic/indexing tests for one-axis downscale, mixed upscale/downscale, targets1×N/N×1/1×1 and borders. Expected values must follow independently evaluated coordinates/arithmetic. Label them local policy tests, not native observations. Keep zero/product/dimension/color rejection tests.
4. Replace the old downscale error assertion in `raster_preprocess.rs` tests with success coverage. In `raster_job.rs::whole_failure_and_mixed_order`, retain mixed-order assertions and move rejected-later-item atomicity to an actually colored source or invalid geometry. Prefer colored source to exercise preparation-specific rejection after valid document admission. Assert document unchanged relative to immediately before the failed operation.
5. Root changes `raster_workflow.rs::mixed_downscale_failure_keeps_source_unchanged_and_reports_specific_cause` into successful downscaled prepare/begin coverage, and preserves its prior atomic failure assertions in a distinct unsupported-color case. Root's failed-export test must also use actual unsupported color/geometry, retaining the preexisting destination bytes and document/history checks. Do not delete failure coverage simply because its former input is now supported.
6. Root verifies attached GUI/CLI/MCP downscale preparation and job-hash agreement, playback, source-preserving project reopen, and an ordinary GUI Process journey. The resulting scan/job is a composition regression under the selected local policy; JOB019 itself captured preprocessing only, so no new native whole-job match is claimed.

All preparation failures remain whole-document and atomic; no partial vector-only output, hidden upsampling or density reduction. No further native observation is required to implement this narrow grayscale extension.
