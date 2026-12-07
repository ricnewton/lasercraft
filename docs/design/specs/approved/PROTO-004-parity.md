# PROTO-004 r1 — offline parity exchange

**Status: approved for codec-only implementation, 9 October 2026.** Contract authored/reviewed by Astra (`/root/astra_planner`); scope reviewed and approved by the coordinator (`/root`) on this date. Approval covers only the offline behavior and synthetic acceptance below, not authenticated device operation. Implement one typed parity request encoder and one pending-reply classifier. This packet performs no I/O: no network, clock, credential discovery/acquisition, cloud calls, token storage, pairing, polling or chained machineInfo request. Existing PROTO-001/002/003 contracts remain unchanged. Host development follows the current team workflow; there is no isolation prerequisite.

## Evidence and limits

OBS-007 analyzes the existing OBS-002/003 captures and installed Studio 1.9.11. Both first parity requests have seven top-level members, in the observed order `type`, `method`, `url`, `params`, `data`, `timestamp`, `transactionId`. The fixed values are `type:"request"`, `method:"GET"`, `url:"/v1/user/parity"`, empty params, and data containing four string members: `userID`, `userKey`, `timezone`, `token`. The first three strings were nonempty; token was empty in both captures. The shared command executor adds epoch-millisecond timestamp and transaction ID. Parity includes `type`; the PROTO-003 machineInfo request intentionally omits it.

The captured parity replies contain code 0, type response, matching numeric transactionId, nonempty string message and empty object data. Static handling treats code 0 as success, optionally reads `data.sessionToken`, and can persist `data.token`; code 406 can enter interactive physical-button/auth-status polling when enabled, otherwise blocks. Codes 503, 409 and other nonzero branches block. No captured parity response exercises those error/token branches. OBS-006's actual code -2 is a **machineInfo** refusal, not evidence of a parity error code.

Field origins remain separate from this codec: userID is account UUID; userKey is service-supplied connect-sign data, not locally derived from a passed account token; timezone is browser-resolved; token comes from a separate serial-keyed cache or empty branch. Static service authorization now identifies a stored nonempty `utoken` assigned directly to the `uToken` HTTP header by the client interceptor. Runtime service acceptance, credential lifetime/admission rules and parity's full device effects remain unresolved; this static path is not evidence that a credential will be accepted. No caller is authorized to send these bytes merely because the offline encoder accepts them.

## Typed constructor and request

Expose an operation equivalent to `start_parity(credentials, timestamp_ms, transaction_id) -> (request_bytes, pending_parity)`. Credentials contain exactly four explicit strings corresponding to the data keys. Accept no caller-supplied method, route, params, JSON body or additional fields. Read neither environment nor stored account state. A pending exchange retains only its expected ID/completion state; it need not retain credentials.

Use these **local input policies**, not claimed device requirements:

1. Timestamp is an integer from 0 through 9007199254740991 inclusive, as in PROTO-003. Transaction ID is an integer from 0 through 65500 inclusive. No allocator or clock is included.
2. userID, userKey and timezone must each contain at least one UTF-8 byte. Token may be empty or nonempty. Do not trim, normalize, parse as UUID/time-zone/token formats, or silently substitute missing values. Nonempty whitespace is preserved; this codec does not validate credentials.
3. Before serialization, reject a combined UTF-8 byte length of the four strings exceeding 65535. This is a bounded-allocation precheck. After JSON escaping/serialization, require the **entire JSON body** to fit 65535 bytes. Escaped control characters, quotes/backslashes and multibyte Unicode must be measured correctly. Reject overflow; never truncate.

Validate in the order above. Errors equivalent to `timestamp_out_of_range`, `transaction_id_out_of_range`, `empty_required_field` (field name permitted, value forbidden), and `request_too_large` are sufficient. On failure return no request and no pending exchange; do not expose a partially serialized credential-bearing body.

Serialize compact UTF-8 with this deterministic field order. This fixture convention follows the observed top-level order; object order is not claimed to be a device semantic requirement. All values here are invented:

```json
{"type":"request","method":"GET","url":"/v1/user/parity","params":{},"data":{"userID":"synthetic-user","userKey":"synthetic-key","timezone":"Etc/UTC","token":""},"timestamp":1700000000123,"transactionId":7}
```

Construct the PROTO-003 instruction profile: bytes 0–2 `BA BE 00`, BE u16 JSON byte length at 3–4, byte 5 `04`, BE CRC-16/ARC of body at 6–7, then BE CRC-16/ARC of bytes 0–7 at 8–9. Append the unchanged serialized body. Compute body CRC before header CRC. Maximum complete payload remains 65545 bytes. Return binary application-envelope bytes, not WebSocket framing, base64 or a file.

Small private framing/classification helpers may be shared with existing codecs, preserving their public behavior and tests. Do not turn this packet into a public arbitrary-command encoder or general authentication framework.

## Pending reply contract

Match PROTO-003's supported parser and validation order: completed state first; envelope match; both CRCs; instruction profile; bounded JSON object; `type:"response"`; valid transactionId, signed-64-bit integer code, string message and object data; then expected transaction ID. Follow PROTO-001's established JSON limits and duplicate-member policy. Accept an empty message as local parser compatibility, although the two captured messages were nonempty. Unknown members are retained without interpretation.

Return equivalent classifications:

- `invalid_envelope`, `checksum_mismatch`, `unexpected_profile`, `invalid_body`, `not_response`, `invalid_response` or `unmatched_response`: no reply result and leave pending. A same-ID incoming request/event must not complete parity. Do not reassign the pending ID from input.
- Matching code 0: `matched_response`, complete once and return the full parsed reply. This means only a supported success-shaped parity response; it does not itself mean connected, Ready, identity retrieved or safe to process.
- Any matching nonzero code: `device_error`, complete once and return the full parsed reply. In particular 406 is terminal here: no physical-button prompt, poll, retry or automatic follow-up. Preserve 503, 409 and unknown codes unchanged; do not fabricate route-specific meanings for -2.
- After completion or explicit local `abandon()`, every receive returns `already_complete` with no second reply. Abandonment emits no bytes. A fresh request/connection uses fresh pending state; this module provides no cross-session recovery.

Returned data may contain `token`, `sessionToken` or unknown members. Preserve them as uninterpreted JSON: no required token field, no truthiness-based persistence, no reuse, no extraction into an active session and no cloud synchronization. Empty data is a valid success case. Schema failure remains pending for offline inspection; a future transport may terminate on that failure, but automatic input loops/timeouts are outside this packet.

## Sensitive-data behavior

Credentials, encoded request bytes, messages and returned data are potentially sensitive. The caller intentionally receives request bytes/full replies; do not promise that they are intrinsically redacted. The codec must not log, print, write files, generate a replay command or include values in errors. Credential and reply/result types must either omit Debug/Display or provide explicit redacted formatting that excludes values, including unknown JSON members. Do not embed an existing unredacted identity-response Debug implementation in a derived parity Debug. Redacted status/code/field-name diagnostics are enough. This is output hygiene, not a claim of memory zeroization or protection against a caller deliberately inspecting returned bytes.

## Synthetic acceptance cases

Implementation authors create fixtures from invented values and identify them as synthetic; no captured credentials or raw vendor packets. Required cases:

1. Exact request JSON/member set/order, empty params, seven top-level keys and four data keys; independently verify envelope length, body/header CRCs and marker. Verify the six-field machineInfo request remains unchanged.
2. Empty required fields; allowed empty/nonempty token; preserved quotes, backslashes, control characters and Unicode. Verify decoded round trip with an independent JSON parser. Test raw-length precheck and exactly 65535-byte encoded body versus 65536 bytes, including an escaping-induced overflow.
3. Timestamp/ID minima, maxima and out-of-range inputs; failed construction emits nothing. No credential-format or timezone coercion.
4. Matching code-0 empty-data reply; matching replies with synthetic token/sessionToken and unknown nested data preserved but not acted on; nonzero 406, 409, 503 and an invented other signed code all complete as device_error. Token-like field types remain uninterpreted rather than becoming authentication state.
5. Same-ID event, wrong ID, missing/wrong-type reply fields, fractional/out-of-range code/ID, non-object body, bad length/CRC/profile, truncated/oversize input. A malformed packet followed by a valid response still yields one result; duplicate success/error and late-after-abandon yield none.
6. Canary credentials/reply fields never appear in available Debug/Display or errors. No module dependency or test performs network, credential-store or file I/O; fixtures may be loaded by tests. There is no callable polling/pairing/persistence/cloud function and receiving any reply emits no command.

Run applicable tests, formatting and strict all-target/all-feature Clippy. A reviewed offline result can feed a later separately scoped loopback parity→identity harness. Do not extend the live qualification entrypoint, GUI, CLI or MCP with credential/network operations in this packet. Successful authenticated device admission remains a separate experiment with legitimate credential sourcing and understood effects.
