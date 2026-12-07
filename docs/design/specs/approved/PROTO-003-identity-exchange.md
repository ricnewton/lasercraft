# PROTO-003 r3 — offline identity exchange

**Status: approved for offline implementation, 9 October 2026.** Coordinator reviewed the Astra-authored contract and independently verified all nine fixture hashes and lengths. This approval establishes no live-device capability. This packet builds one instruction-envelope request and classifies synthetic replies to it. It has no socket, TLS, credential, parity, keepalive, device endpoint, processing or generic arbitrary-command API. PROTO-001 and PROTO-002 remain unchanged.

**Revision 2, 10 October 2026:** coordinator approved a bounded correlation-ordering change: validate the response discriminator and transaction ID before applying the pending getter's result schema. Integrity checks and matching-response validation remain unchanged. This addresses a possible failure mode on a retained session; it is not evidence that a delayed malformed response caused the observed identity-stage failure. See the [review and verification note](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/identity-correlation-ordering.md).

**Revision 3, 10 October 2026:** the coordinator-approved response-dispatch compatibility packet follows the native receive dispatcher described in the consolidated communications audit, W:15273–15280 and 15684–15743. Integrity-valid top-level arrays are notification batches, never element-wise acknowledgements. Response correlation falls back to `data.transactionId` only when the top-level ID is absent or null. Missing/nonstring message projects as empty while original JSON, integer code, object data and expected-identity gates remain intact. This is a bounded interoperability change; no captured failure establishes its live causality.

## Evidence and policy boundary

The session findings and transport researcher's direct clarification describe the same instruction constants in OBS-002 and OBS-003: prefix bytes 0–2 `BA BE 00`, byte 5 `04`, BE u16 body length at 3–4, BE CRC-16/ARC of body at 6–7 and of prefix bytes 0–7 at 8–9. Across the two captures, 276 and 256 envelopes respectively match the reported length/CRC relationships. These constants identify this observed instruction profile, not a universal device protocol or authenticated message.

The researcher confirmed that every captured machineInfo request has exactly six fields: string `method`, string `url`, object `params`, object `data`, numeric `timestamp` and numeric `transactionId`. **There is no `type` key** in these requests in either capture. The renderer's request construction uses `Date.now()` for the timestamp, establishing Unix epoch milliseconds. The researcher's renderer-AST check found a command counter initialized to 0: generation increments it, wraps to 0 when it exceeds 65,500, and returns the value; an explicit reset also sets it to 0. Thus ordinary first generation is 1 and the wrap sequence includes 65,500 then 0. Other traffic such as ping may reuse an ID and need not consume this counter. All observed replies have `type:"response"`, numeric `code` (observed value 0), string `message`, object `data` and numeric `transactionId`.

OBS-002 has no simultaneously outstanding requests with the same ID; one ID is reused sequentially by a different route. This supports live-pending correlation, not globally unique IDs. This contract's one-request state, supported integer range, serialization order and failure categories are local implementation choices. Device acceptance of independently constructed requests remains untested.

## Minimal API and request encoding

Expose one operation equivalent to `start_identity(timestamp_ms, transaction_id) -> (request_bytes, pending_exchange)`. The timestamp is an explicit nonnegative integer at most `9007199254740991`, a local exact-JavaScript-number bound. The transaction ID is an explicit integer from 0 through 65,500 inclusive, matching the observed ordinary command-counter range. Do not read a clock, invent an ID allocator or accept arbitrary request JSON. No state changes occur on invalid arguments. The returned exchange binds to that exact transaction ID and begins pending.

Serialize this exact object as compact UTF-8 JSON, using the displayed field order as a **local deterministic fixture convention**:

```json
{"method":"GET","url":"/v1/device/machineInfo","params":{},"data":{},"timestamp":1700000000123,"transactionId":7}
```

The displayed timestamp and ID are invented examples. `params` and `data` must stay empty, the method/route are fixed, and `type` must be absent. Do not include credentials, action fields or a caller-supplied route. The body must fit 65,535 bytes; the complete input/output cap remains 65,545 bytes.

Construct bytes 0–9 as `BA BE 00`, body length at 3–4, `04`, body CRC at 6–7 and header CRC at 8–9, then append the body. Calculate the body CRC first so that header coverage includes its stored value. Use the exact CRC-16/ARC arithmetic in [PROTO-002](PROTO-002-checksum-inspector.md). Return one complete binary WebSocket payload, not WebSocket framing or base64. The envelope helper can be private; do not expose a generic command encoder in this packet.

## Reply classification and pending state

An operation equivalent to `pending_exchange.receive(bytes)` evaluates one complete payload with the existing [PROTO-001](PROTO-001-envelope-inspector.md) and PROTO-002 inspectors. Apply these checks in order: r1 envelope must match; both CRC comparisons must match; bytes 0–2 and 5 must match this instruction profile; body class must be an eligible `json_object` or validated top-level array. Reject failures as `invalid_envelope`, `checksum_mismatch`, `unexpected_profile` or `invalid_body` respectively, leaving the exchange pending and exposing no identity result. Never normalize or rewrite received bytes.

A validated top-level array returns `not_response`, exposes no identity result and leaves the exchange pending. Do not iterate its elements or acknowledge matching-looking replies within it. The caller applies existing unsolicited budgets and operation deadlines. Scalars, malformed/overdeep JSON and oversized inputs retain their prior rejection classifications.

For an eligible JSON object:

- If `type` is absent or differs from string `response`, return `not_response` without completing the request. An event or incoming request with the pending ID must never satisfy it.
- Select the top-level transactionId unless absent/null, then select data.transactionId. A present invalid or foreign top-level ID suppresses nested fallback. The selected ID must be represented by an integer from 0 through 65,500 inclusive. A missing, wrongly typed or out-of-range ID gives `invalid_response`, leaving it pending.
- A response with a valid different transactionId returns `unmatched_response`, leaving it pending, before inspecting code, message or data. Do not discard or rewrite the expected ID in response to it. Such a response cannot supply identity or readiness evidence, even if its result fields would satisfy this getter's schema.
- Only a matching-ID response must then have code represented by an integer in signed 64-bit range and object data. Missing/wrong-type code or data fields give `invalid_response`, leaving it pending. These type/range constraints are the supported parser contract, not proof of every device error format. Missing/nonstring message projects as an empty string; a string is preserved. The original full JSON retains any absent, null or differently typed message without normalization. Correlation does not bypass the preceding envelope, checksum, profile, response-discriminator or transaction-ID checks.
- A matching response with code 0 returns `matched_response`; a matching nonzero code returns `device_error`. Both return the original parsed data object, message and code, retain unknown object members and complete the exchange exactly once. No identity field is mandatory in this revision; missing firmware/model fields remain missing. Code 0 establishes only the observed response convention, not Ready or processing safety.
- After completion, further receive calls return `already_complete` with no second result. Provide an explicit local `abandon()` operation for a caller's timeout/disconnect; it completes without a response and emits no bytes. Following abandonment, replies also return `already_complete`. Create a fresh exchange for a fresh connection/request; do not resume the old one.

Preserve the complete parsed reply object when returning a matching response so unknown members are not lost. Keep raw input caller-owned and do not log raw bytes, identifiers or parsed values by default. Timing and automatic retries are outside this packet. The same bounded JSON policy as r1 applies, including duplicate-member handling; this parser is not an authenticity mechanism.

## Synthetic fixtures and acceptance

[The manifest](../../../../tests/fixtures/specs/approved/fixtures/PROTO-003/manifest.json) records wholly synthetic packets, hashes and expected classifications for a pending ID of 7. Prefix constants and field names come from the research; all timestamps, identifiers, identity data, error codes and message bodies are invented. The packets are not known wire-valid and must never be replayed.

The request fixture fixes the local deterministic serialization convention. Response fixtures cover success with unknown data members, same-ID event, wrong-ID response, invented nonzero error, a historical numeric-message fixture now accepted with empty projection, corrupted CRC, a recomputed but different profile, and a valid envelope containing a notification array. Every receive case starts from a fresh pending exchange unless its sequence says otherwise.

Implementation tests must also cover invalid constructor ranges, duplicate response after success/error, explicit abandonment followed by a late response, truncated/oversize/extra-tail input, and a malformed packet followed by a valid response. Confirm unknown reply/data members survive, input bytes remain unchanged and no error path generates an additional request. Retain all prior inspector fixtures. Run applicable unit/integration tests, formatting and strict Clippy checks. No dependency or API in this packet should perform network or credential I/O.

Revision 2 also requires wrong-ID replies with missing or wrongly typed result fields to remain unmatched and pending, followed by successful matching correlation. The same malformed code/data fields with the matching ID must remain invalid; invalid IDs and corrupt envelopes/checksums/profiles must retain their existing classifications regardless of result fields. Retained-session integration must demonstrate that ignoring a foreign reply remains bounded by the existing unsolicited-message limit and operation deadline, with no request retry and no downstream frame action before successful identity validation. Revision 2 left the original nine fixture bytes and classifications unchanged. Revision 3 preserves their bytes/hashes but changes the numeric-message fixture to matched_response and the array fixture to not_response in the manifest.

Revision 3 tests additionally cover array elements carrying matching-looking identity/command responses, corruption/profile/size/depth guards, missing/null nested-ID fallback and present invalid/foreign top-level precedence. Optional-message success preserves original JSON while matched bad code/data and expected-identity mismatches remain terminal. Fake peers interleave separate notifications and actual identity/config/Stop replies; array exhaustion retires without retry, file pairing before identity validation or additional jobs.

## Explicitly unresolved before a real connection

WSS session-ID creation, Origin requirements, TLS trust, credential sourcing and parity effects remain separate research. There is no parity encoder in this packet. Runtime-infos is deferred to a separate typed getter. The opaque `/v1/parts/control` POST is excluded; its occurrence after the first identity query does not justify copying it into startup. Live interoperability requires the actual connection/setup facts, rather than a successful synthetic round trip alone. Host implementation needs no formal isolation gate under the current team workflow.
