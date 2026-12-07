# PROTO-001 r1 — passive envelope inspector

**Status: approved for offline decoder implementation, 9 October 2026, conditional on the separate implementation-agent isolation gate. Decoder only.** This contract is for offline inspection of one already-collected binary WebSocket message. It defines no socket, device address, sender, encoder, authentication, checksum, keepalive, command, or upload behavior. A matching envelope means only “consistent with OBS-002”; it does **not** mean a message is wire-valid, safe, authorized, or meaningful to the cutter.

## Evidence versus parser choices

The OBS-002 findings report 276 deduplicated binary WebSocket messages from one Studio session. Each decoded message had a 10-byte prefix. At **zero-based byte offsets 3 and 4**, an unsigned big-endian 16-bit value equaled the number of bytes from offset 10 to the end of the message (276/276). The 240 messages on one connection had UTF-8 JSON-object bodies; the other 36 had one-byte non-JSON bodies. Prefix bytes other than the length field have no approved meaning. This is capture-scoped evidence, not a statement about all Studio versions, firmware, message types, or device limits.

The inspector choices below are **local parser policy**, not observed device rules: a maximum input size, explicit error categories, strict UTF-8 decoding, bounded JSON decoding, JSON-object classification, and the decision to skip body classification when the envelope length does not match. Changing an opaque prefix byte does not fail inspection because no prefix signature has been established.

## Input and result

Input is a single **complete binary WebSocket message as bytes**. It starts at the first byte of the binary WebSocket payload, after WebSocket framing has been removed. If the source is a CDP `Network.webSocketFrame*` event with opcode 2, its `payloadData` must first be base64-decoded by the collection layer; the inspector never receives the base64 characters. Text WebSocket frames, fragments and streams are outside this contract.

The result contains:

| Field | Meaning |
| --- | --- |
| `inputBytes` | Exact byte count supplied by the caller. |
| `envelopeStatus` | One of `match`, `input_too_large`, `too_short`, `length_mismatch_truncated`, or `length_mismatch_extra`. |
| `opaquePrefix` | For inputs of 10–65,545 bytes, an unchanged view/copy of bytes 0–9; for `too_short`, all available bytes. Absent for `input_too_large`. No interpretation except the length field. |
| `declaredBodyBytes` | Unsigned value `(byte[3] << 8) | byte[4]` only for inputs of 10–65,545 bytes; otherwise absent. |
| `observedTailBytes` | `inputBytes - 10` only for inputs of 10–65,545 bytes; otherwise absent. This is a byte count, never a character count. |
| `observedTail` | All bytes from zero-based offset 10 through the end, unchanged, only for inputs of 10–65,545 bytes. On a mismatch, this remains the full observed tail and must not be silently truncated to the declared length. A borrowed slice is sufficient. |
| `bodyClass` | For `match`: `json_object`, `valid_json_non_object`, `invalid_json`, `invalid_utf8`, or `inspection_limited`. For other envelope statuses: `not_attempted`. |
| `jsonObject` | Optional parsed object only when `bodyClass=json_object`; no application-state mapping or defaults. It is a convenience representation; the unchanged raw body is authoritative. Duplicate names use the last value under the local policy below. |
| `jsonLimit` | Present only for `inspection_limited`: `nesting_depth` or `numeric_range`, under the exact local limits below. This does not claim the body is invalid JSON or unsupported by the device. |

The inspector must leave the caller's input unchanged. It must not log raw bytes or parsed values by default; callers decide separately how to protect evidence that may contain identifiers or credentials.

## Decision procedure

1. Apply the **chosen** maximum complete-message size of **65,545 bytes**. If `inputBytes > 65,545`, return `input_too_large` without reading the header or classifying the body. This cap is 10 prefix bytes plus the largest value representable by the observed 16-bit field. It is an inspector resource bound, **not** a measured device maximum or evidence that all smaller messages are supported.
2. If `inputBytes < 10`, return `too_short`. Keep the available bytes unchanged; do not attempt to read offsets 3–4 as an envelope length or classify a body.
3. Read the 16-bit unsigned big-endian `declaredBodyBytes` from **zero-based offsets 3–4**. Set `observedTailBytes = inputBytes - 10`. Preserve bytes 0–9 as opaque and bytes 10 onward as the observed tail.
4. If `observedTailBytes < declaredBodyBytes`, return `length_mismatch_truncated`. If greater, return `length_mismatch_extra`. In either case, preserve the entire observed tail, set `bodyClass=not_attempted`, and do not treat any prefix of the tail as an accepted message. If equal, return `match` and classify the body.
5. For a match, decode the body bytes as **strict UTF-8**. Invalid UTF-8 yields `invalid_utf8`. Apply the bounded JSON policy below. A policy refusal yields `inspection_limited` and its reason; do not call it malformed JSON. A syntax/string-decoding error yields `invalid_json`. Successful parsing with an object as the top-level value yields `json_object`; all other JSON values yield `valid_json_non_object`. No schema keys are required. The empty body has `invalid_json`, while `{}` has `json_object`.

### Bounded JSON policy (local inspector choices)

- Maximum simultaneous object/array nesting is **64**, counting a root container as level 1. Before recursive parsing, check depth while respecting JSON string/escape boundaries; stop on level 65 with `inspection_limited` / `nesting_depth`. This resource check takes precedence over subsequent JSON syntax checking. Never recurse without an enforced bound.
- Integer number tokens without fraction/exponent must fit **signed 64-bit or unsigned 64-bit** range (`-9223372036854775808` through `18446744073709551615`). Other numeric tokens must parse to a finite IEEE-754 binary64 value; overflow to infinity is a `numeric_range` inspection limit. Decimal/exponent rounding and underflow follow that binary64 conversion only in the optional convenience representation; raw body bytes remain unchanged and authoritative. Numeric range refusal is `inspection_limited`, not `invalid_json`. Nonstandard `NaN`/`Infinity` tokens are invalid JSON.
- Duplicate object names are accepted with **last member wins** in `jsonObject`; the complete original body preserves every member. No member is interpreted as a device field. Escaped unpaired Unicode surrogates are rejected as `invalid_json` by this local strict-string policy. Trailing JSON whitespace is accepted; trailing non-whitespace or a second JSON value is not.
- `jsonObject` may be omitted. If emitted, it follows these stated conversion rules; never replace raw tail evidence with the convenience representation. Limits are inspector policy, not findings about Studio or the cutter.

JSON decoding is an inspection convenience. A `match` with a non-JSON body is still a matching envelope; the observed short-message connection is one example. The inspector does not infer that such a body is a keepalive, error, command or safe device operation. No checksum or fixed-header comparison is permitted in this revision.

## Wholly synthetic fixtures

The fixtures in [fixtures/PROTO-001](../../../../tests/fixtures/specs/approved/fixtures/PROTO-001/manifest.json) were generated for this contract from **invented opaque headers and invented bodies**. The normal fixture prefix uses the visible synthetic marker `SYN`; the changed-header case uses `ALT`. These header bytes were chosen for tests and were never copied from a capture or vendor package. They are **not known wire-valid and must never be replayed**. Expected outcomes were specified independently of any decoder implementation in the fixture manifest.

| Fixture | Bytes | SHA-256 | Expected envelope / body class |
| --- | ---: | --- | --- |
| `valid-empty-object.bin` | 12 | `b1798a596e2afc2e13312cfe3f73fdf3b468ba4341f05e9f7fe9b86c603511cb` | `match` / `json_object` |
| `valid-small-object.bin` | 41 | `f6d9c6329744b00f32cb1dc14e64f186b16d4f86679b5e5e19e1355b8e4fbeb6` | `match` / `json_object` |
| `valid-unicode-object.bin` | 24 | `a9965dc59109ae11a369e6fac5114d8dd36b5f90bf79f068bf1b32e3941cccba` | `match` / `json_object`; 14-byte body includes a multibyte character |
| `valid-nonjson-binary.bin` | 13 | `29ac0d999d579255cb4eeadd886042b63c870c605538ce3530682924afa24a1f` | `match` / `invalid_utf8` |
| `short-prefix.bin` | 9 | `8ee66f2ec3af8a9e585f9a29b3cfe607c5137bbb371f72de9451a2a8823b70f6` | `too_short` / `not_attempted` |
| `declared-too-long.bin` | 12 | `f3b436107adc67e61e5479e1186d7b22e68ec727b51c5952e19f52a3f3ac9cc5` | `length_mismatch_truncated` / `not_attempted` |
| `extra-trailing.bin` | 13 | `4e6732e009fa9501fb89d1c25d37ac41d82202f7cc0d20a9da13c82f92eb0e0b` | `length_mismatch_extra` / `not_attempted` |
| `malformed-utf8.bin` | 22 | `77f2a8928e5cea7fc79deba553eb65216890353ee49a12a96f903545c0ffde75` | `match` / `invalid_utf8` |
| `malformed-json.bin` | 16 | `e4a613550e695d4cfd1735d41491eb8bc79bd64883b0291f54882bc61b904778` | `match` / `invalid_json` |
| `changed-opaque-header.bin` | 12 | `f5c5db2e0849d3b48fdf485cb69a52806dcce09f8cd47b422bce9eae6bf43391` | `match` / `json_object` |
| `valid-json-array.bin` | 12 | `9abf287c6f303bee05f385f1e8ff0e6b66c2e17e080767c639c900b71710a863` | `match` / `valid_json_non_object` |
| `oversize-input.bin` | 65,546 | `8ad80699c456c25190f69a055d82beb1d490729021eaba890f6712bfa6d92673` | `input_too_large` / `not_attempted` |

The fixture manifest records the declared byte length and observed tail byte length for each case. A reviewer can verify the file hashes and expected results without possessing the restricted capture. This approved revision authorizes only an offline inspector after the separate implementation-agent isolation gate. It does not authorize an identity/status client or contact with the device.


### Additional reviewer-authored boundary fixtures

The manifest also includes `empty-body.bin`, `exact-input-cap.bin` (65,545 total bytes), `depth-64.bin`, `depth-65.bin`, `integer-overflow.bin`, `exponent-overflow.bin`, `duplicate-keys.bin` and `null-body.bin`. These eight fixtures use invented SYN headers and demonstrate only local parser policy. The manifest is authoritative for their sizes, hashes and expected outcomes. `jsonObjectIfPresent` asserts the representation only if the implementation emits that optional field.

## Approval record

Reviewer: main planner/specification reviewer `/root/astra_planner`, 9 October 2026. The original 12 fixture hashes, lengths, envelope statuses and JSON/UTF-8 classifications were independently checked. Eight synthetic boundary fixtures and the explicit bounded JSON policy were added before approval. See [review record](PROTO-001-review.md). No raw capture, credentials, vendor source or production assets were supplied to the reviewer. This approval establishes a limited specification and released synthetic corpus; implementation, conformance and hardware results remain unpassed.
