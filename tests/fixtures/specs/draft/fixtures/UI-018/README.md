# UI-018 text metadata fixture

`observed-text-metadata.json` normalizes private `/tmp/UI018-*.json` observations. The companion research note explains the UI sequence and limits. Raw bytes are pinned per capture; UUIDs and floating residuals remain exact observed values.

The fixture omits glyph path text. Each child path records its UTF-8 SHA-256, retained canvas bounds/transforms, compound flag, and per-contour M/L/Q/Z counts. Character correspondence follows the single-line layout's nonempty glyph paths in these bounded ASCII fixtures; this is not a general shaping algorithm.

`font_data_canonical_sha256` hashes Python JSON serialization with sorted keys, compact separators, `ensure_ascii=False`, and no trailing newline. It is a comparison recipe for this packet, not a vendor cache key or standardized canonical JSON.

Diagnostic signed areas sample each quadratic at k/256 for k=1…256, connect line segments and close the contour, then apply the shoelace formula in untransformed retained glyph coordinates. Their signs help distinguish holes from disconnected filled components. Their magnitudes are approximations and are not Studio's tessellation, exact glyph areas, world-space bounds, or native processing evidence.

The source clone-edit attempt with unchanged text is retained and labeled failed in the note. The file label `clone-arial` is retained verbatim, while actual serialized font identity is Consolas. Capture chronology comes from `observed_utc` and root's sequence, not filename sorting. No font file/version identity or machine artifact is claimed.

`persistence-comparison.json` pins the saved XS and its members, records every changed fontData numeric field, and verifies reopened fontData equals the persisted display data by ID. It omits member contents and font contours. Its unchanged-path claims compare raw UTF-8 strings, not sampled approximations.
