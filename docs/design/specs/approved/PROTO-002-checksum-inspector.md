# PROTO-002 r2 — offline checksum inspector

**Status: approved for offline implementation, 9 October 2026.** This is an additive check on messages whose envelope status is `match` under [approved PROTO-001 r1](PROTO-001-envelope-inspector.md). PROTO-001 remains unchanged. This contract defines no sender, encoder, connection, device address, authentication, command, repair or upload behavior. Matching CRCs do **not** establish authenticity, wire validity, safety, device acceptance or permission to contact hardware.

## Evidence and chosen boundary

The OBS-002 header research reports that two CRC-16/ARC relationships matched all 276 deduplicated binary messages in one pinned Studio/device session, separately in both directions on both observed connections. It also locates CRC markers and the reflected polynomial representation in the installed renderer bundle. This is capture-scoped evidence; other sessions, software/firmware versions, malformed messages and device responses to altered bytes remain unobserved.

The **chosen inspector policy** is to evaluate those two relationships only after PROTO-001 has accepted the 10-byte envelope and exact body byte length. Both comparisons are reported independently. A mismatch is an offline observation, not a parser crash, device error code or command rejection. No fixed value is required at opaque offsets 0–2 or 5.

## Input and result

Input is the same single complete binary WebSocket **payload as bytes** used by PROTO-001. CDP base64 decoding and WebSocket framing removal happen before either inspector. The inspector obtains a PROTO-001 r1 result for those exact unchanged bytes. A public byte-input API must establish that result itself; it must not trust an unrelated caller-supplied `match` status to permit header indexing. The PROTO-001 limit of **65,545 input bytes** and all of its envelope and body-classification rules remain authoritative; PROTO-002 adds no larger acceptance range.

The additive result has exactly two independent fields:

| Field | Values | Meaning |
| --- | --- | --- |
| `bodyCrcStatus` | `match`, `mismatch`, `not_attempted` | Comparison of the observed unsigned big-endian 16-bit value at **zero-based byte offsets 6–7** against CRC-16/ARC over the raw body bytes from zero-based offset 10 through the end. |
| `headerCrcStatus` | `match`, `mismatch`, `not_attempted` | Comparison of the observed unsigned big-endian 16-bit value at **zero-based byte offsets 8–9** against CRC-16/ARC over exactly prefix bytes at zero-based offsets **0–7**. This input includes the stored body CRC bytes at 6–7 and excludes both the stored header CRC at 8–9 and the body. |

No combined “valid packet” status is defined. The inspector must not change, normalize or replace the original bytes, PROTO-001 result, JSON body class, or raw body. It need not expose the observed or computed CRC numbers; the two comparison statuses are sufficient.

## CRC calculation and decision procedure

CRC-16/ARC here has width 16, initial register **0**, reflected polynomial **`0xA001`** (canonical polynomial `0x8005`), input and output reflection, and final XOR **0**. Process input bytes in order: XOR each byte into the low register byte, then perform eight least-significant-bit-first rounds, shifting right and conditionally XORing `0xA001` when the prior low bit is one. Keep the register to 16 bits. The conventional check input ASCII `123456789` gives **`0xBB3D`**; the empty byte string gives **`0x0000`**. Those values define the algorithm, not captured header values.

1. If PROTO-001 returns any `envelopeStatus` other than `match`, return **`not_attempted` for both fields**. Do not read offsets 6–9 or compute either CRC, including for a short prefix, length mismatch or over-limit input.
2. For a matched envelope, compute the body CRC over the complete, unchanged raw body bytes `input[10..inputBytes]`. Compare it with the big-endian 16-bit value at offsets 6–7 and set `bodyCrcStatus` to `match` or `mismatch`.
3. Independently compute the header CRC over the eight unchanged bytes `input[0..8]` (offsets 0–7). Compare it with the big-endian 16-bit value at offsets 8–9 and set `headerCrcStatus` to `match` or `mismatch`. Do this even when the body comparison mismatches.

The comparisons do not depend on PROTO-001's UTF-8/JSON classification. An empty, binary, invalid-UTF-8, malformed-JSON or `inspection_limited` body is still checked when its envelope status is `match`. A changed opaque header byte can make only the header comparison mismatch; a changed body byte can make only the body comparison mismatch. These are offline fixture outcomes, not observations of a device accepting or rejecting altered messages.

## Wholly synthetic review corpus

[The fixture manifest](../../../../tests/fixtures/specs/approved/fixtures/PROTO-002/manifest.json) records byte counts, SHA-256 hashes, purposes and independent expected statuses. All packet fixtures use **invented** readable marker bytes (`SYN`, `ALT`, or one synthetic flipped variant), invented bodies and computed synthetic CRCs. No byte sequence was copied from a vendor package or capture. These packets are **not known wire-valid and must never be replayed**. The nine-byte `crc-check-123456789.bin` is an algorithm vector, **not** an envelope-inspector input.

| Fixture | Bytes | SHA-256 | Expected body / header CRC status |
| --- | ---: | --- | --- |
| `crc-check-123456789.bin` | 9 | `15e2b0d3c33891ebb0f1ef609ec419420c20e320ce94c65fbc8c3312448eb225` | Algorithm check `0xBB3D`; envelope statuses not applicable |
| `valid-empty-body.bin` | 10 | `eeb414eb5e3b84a34095ce664dcd188e9deac3d6a73c6ef3d8e8d461340e3f0b` | `match` / `match`; body CRC `0x0000` |
| `valid-synthetic-json.bin` | 30 | `072e25662af25e1d08e4886120db57df2566033ab4d5d2280a672de293f000fe` | `match` / `match` |
| `header-byte-flip.bin` | 30 | `1ebad2273794a978e413ce531bea5514aba6f4d07d8a0b3f1f18f3208210f575` | `match` / `mismatch` |
| `body-byte-flip.bin` | 30 | `ec6f53a9c8aa0bcf415d6bbed4d9759b046b3990b5dccd438239d6674eb7683d` | `mismatch` / `match` |
| `both-byte-flips.bin` | 30 | `3902ed90276d1ceb03863b37fe596641e3d06de70017a01101d51c785d282b50` | `mismatch` / `mismatch` |
| `valid-unicode-json.bin` | 25 | `d91f7b240829699317a508e043d702a2538482a1c87497e883fb55d1bdbfe5ed` | `match` / `match`; length counts UTF-8 bytes |
| `valid-nonjson-body.bin` | 12 | `f2c901f5483d4ed42745f3fd262d2ad3c37772a7f15df78ce41121a6aef8185b` | `match` / `match`; JSON classification is irrelevant |
| `valid-alternate-opaque-header.bin` | 12 | `8cf3e9099d0bded0fc395d64b4a43d68f87003286c994f919b585c69f5509741` | `match` / `match`; no fixed-header-byte rule |
| `length-mismatch.bin` | 30 | `3ea46ce21d8ce92a87483fc1ca5323fe862dd569e523a43da8f0c37a6a31d476` | `not_attempted` / `not_attempted`; PROTO-001 reports `length_mismatch_truncated` |

The existing PROTO-001 r1 fixtures retain their approved **envelope and body-classification** expectations. Their invented prefixes were created before CRC-16 inspection was specified; a CRC mismatch on one of those fixtures must not retroactively fail or rewrite a PROTO-001 envelope test. PROTO-002's statuses are a separate, opt-in offline result under this approval.


## Review and implementation handoff

Approved by main planner/specification reviewer `/root/astra_planner`, 9 October 2026; see [review record](PROTO-002-review.md). All ten synthetic fixture hashes, sizes and expected outcomes were independently verified. Host implementation may proceed under the current team workflow; formal access isolation is not a prerequisite. This approval covers the separate offline checksum result only and leaves PROTO-001 r1 unchanged.
