# PROTO-001 r1 review

Reviewer: main planner/specification reviewer `/root/astra_planner`, 9 October 2026.

**Decision: approve the [r1 offline envelope inspector](PROTO-001-envelope-inspector.md) and its [20 synthetic fixtures](../../../../tests/fixtures/specs/approved/fixtures/PROTO-001/manifest.json) for a future isolated implementation packet.** This is specification approval. The separate implementation-agent isolation gate has not passed; no implementation or hardware acceptance is claimed.

## Inputs and provenance

Reviewed the sanitized OBS-002 transport findings, draft PROTO-001 and its 12 invented fixtures. No raw capture, guest filesystem, credentials, vendor source, extracted assets or screenshots were inspected. The coordinator reports a private correlation audit with zero same-ID overlaps, unmatched replies or outstanding requests in the captured session. That supports unique pairing within this capture only; the inspector does not implement correlation.

| Reviewed artifact | SHA-256 |
| --- | --- |
| Source draft PROTO-001 | `e6d62e253c68bc997f90b373c8a28799110f639f1233a93637d8610212dfe433` |
| Approved PROTO-001 r1 | `607a012d07d185ac63651b5fe45393f0426eb6b2e3f7cdbfbd024e9b3749993d` |
| Approved fixture manifest | `ab29318db21d997bb5a8fe966349753043cce1c7777f73c438c52d92dfe8ccea` |

Relocation verification, 9 October 2026: references above identify the current files under `docs/design/specs`; Markdown links changed during the documentation move. All 20 fixture sizes/hashes and all local links in the approved contract/review were rechecked. Fixture bytes and approval scope are unchanged.

## Changes required by review

Added a local bounded JSON policy: nesting at most 64, signed/unsigned 64-bit integers, finite binary64 decimal/exponent values, explicit `inspection_limited` results, last-member-wins duplicate keys and strict Unicode strings. These are inspector choices, not inferred device constraints. Raw body bytes remain authoritative even when convenience decoding rounds a number or drops a duplicate member.

Added eight wholly synthetic boundary cases: empty body, exactly the input cap, depths 64 and 65, integer overflow, exponent overflow, duplicate keys and JSON null. All use invented headers and bodies and are not known wire-valid. The original 12 fixtures were retained unchanged.

## Verification and implementation acceptance

An independent review script checked all 20 fixture hashes, sizes, envelope statuses, declared/observed lengths and expected UTF-8/JSON classifications against the approved manifest. It separately computed depth and numeric limits and the optional duplicate-key representation; all passed. This is fixture verification, not testing a Rust implementation. The corpus is deliberately small and is not exhaustive parser coverage.

The isolated implementation must pass every manifest case and meaningful tests for unchanged input/tail preservation, absent fields on rejected input and suppression of raw logging. Test string-aware depth counting, signed/unsigned integer endpoints, invalid constants, escaped unpaired surrogates and trailing JSON data as explicit policy cases; these need not become new recorded fixtures. All wrappers must call the same inspector. Run the repository's required formatting, strict Clippy and unit/integration checks. Do not add a network dependency, encoder, socket, device endpoint or live query to this packet.

## Limits

The observed prefix/length relation is capture-scoped. Other prefix bytes, integrity, authentication, message semantics, timeouts, reconnect behavior and device effects remain unresolved. An envelope match establishes neither wire validity nor safety. The new parser limits establish neither malformed JSON nor device limits. This approval does not unlock an identity/status client, processing operation or synthetic packet replay.

The next receiving environment is a dedicated Linux implementation VM, pending provisioning and verified access-denial/tool-surface gates. The rejected nested Bubblewrap approach must not be used by weakening host AppArmor or disabling its inner sandbox. Transfer only the approved contract/fixtures and explicitly cleared original inputs into a fresh agent context; record their hashes and receiving-environment verification before starting implementation.
