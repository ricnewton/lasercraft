# PROTO-005 r1 — offline runtime-infos exchange

**Status: approved for bounded offline codec implementation, 9 October 2026.** Contract authored/reviewed by Astra; coordinator confirmed the fixed-getter reuse and offline-only scope. Astra-authored from OBS-009. Build one fixed getter codec and optional safe public projection. No transport, profile loading, clock, device call, polling, UI/CLI/MCP action or change to the qualified parity → identity sequence belongs to this packet.

## Evidence and limits

Reanalysis of OBS-002/003 found one matched runtime request/reply in each capture. Both requests contain exactly six fields: method GET, url `/v1/device/runtime-infos`, params `{}`, data `{}`, integer timestamp and transactionId. **No type key.** Both observed IDs were 19, a sequence value rather than a required constant. Use the existing command timestamp/ID contract from [PROTO-003](PROTO-003-identity-exchange.md); the extraction did not independently revalidate CRCs.

Successful captured replies have type response, matching ID, code 0, string message and object data. Observed data includes string `alarmInfo.desc`, string `curAlarmInfo.desc`, numeric `cpuTemp` (36 and 38), `curMode` with mode string `P_IDLE`, empty subMode string, private taskId string and desc string, and string devTime. These are observed shapes, **not mandatory fields or complete enums**. Temperature units/sensor/range, alarm meaning/completeness, time format and task semantics are unknown. `P_IDLE` is not evidence of Ready, safe processing, a persistent connection or complete runtime-state coverage.

The reference requests occurred after wider startup traffic containing an unexplained POST. Independent identity success in OBS-008/010 does not prove runtime-infos prerequisites. This offline contract neither performs nor qualifies a runtime device request, and must not cause replay of startup POSTs.

## Constructor and exact bytes

Provide `start_runtime(timestamp_ms: u64, transaction_id: u64)` returning one encoded request and independent pending state. Timestamp range is 0 through 9007199254740991; ID range 0 through 65500. Validate timestamp before ID, emitting existing-equivalent range errors with no bytes or pending state on failure. No clock/ID allocator or arbitrary method/route/body is accepted.

Deterministic compact UTF-8 fixture convention (invented timestamp and ID):

```json
{"method":"GET","url":"/v1/device/runtime-infos","params":{},"data":{},"timestamp":1700000000123,"transactionId":7}
```

Exactly six keys in that order, empty params/data, no type. Encode the same instruction envelope as PROTO-003: prefix `BA BE 00`, big-endian u16 body length at bytes 3–4, marker `04` at 5, big-endian CRC-16/ARC of body at 6–7, then CRC-16/ARC of bytes 0–7 at 8–9. Compute body CRC first. Body/complete caps remain 65535/65545 bytes. Return application-envelope bytes, not WebSocket framing/base64.

## Correlation and parsed reply

Preserve the existing pending-exchange validation order and JSON limits exactly:

1. Already complete/abandoned returns `already_complete` before inspecting input.
2. Envelope match, both CRC matches, fixed instruction profile, bounded JSON object; failures are respectively `invalid_envelope`, `checksum_mismatch`, `unexpected_profile`, `invalid_body`.
3. type must be string response; otherwise `not_response`.
4. transactionId must be supported unsigned integer 0..65500, code signed i64 integer, message string, data object; otherwise `invalid_response`. Validate schema before ID matching.
5. Wrong valid ID gives `unmatched_response`. Matching code0 gives `matched_response`; any matching nonzero code gives `device_error`. Both matching outcomes complete exactly once and return the parsed reply.

All earlier failures leave pending and return no reply. `abandon()` locally completes without output; later receives yield already_complete. Events carrying the expected ID do not complete the exchange. Correlation is to a single live pending request, not globally unique IDs, route guessing or device mode. No route field is required in a response. Malformed-then-valid sequences remain inspectable offline; transport behavior is outside scope.

Returned `RuntimeResponse` preserves full parsed reply, code/message and original parsed data including all unknown nested fields. No runtime data member is required for a protocol-success-shaped response; `{}` is valid. Malformed/missing runtime fields affect only their optional projection, not correlation or code0 classification. Retain the established JSON duplicate-member policy; do not rewrite input bytes or claim byte-for-byte JSON formatting preservation after parsing.

Raw response/result types omit Debug/Display/Serialize or provide explicit redacted formatting. Do not publicly alias an identity result with unredacted derived Debug. Caller access to the deliberately returned raw parsed reply remains possible; this is output hygiene, not memory isolation. No logs, files or commands are emitted by the codec. Unknown alarm text, taskId, devTime and arbitrary reply members remain private by default.

## Small optional public projection

Implement a pure `project_public_runtime(&RuntimeResponse) -> Option<PublicRuntime>` if included in the same packet. Nonzero code or nonobject data returns None; a valid code0 object returns Some with optional fields:

```text
PublicRuntime {
    mode: Option<String>,
    sub_mode: Option<String>,
    cpu_temperature_raw: Option<f64>,
}
```

- `mode` reads only `data.curMode.mode`, accepts a nonempty string of at most 80 UTF-8 bytes, preserves it unchanged and applies no enum mapping, translation, trimming or Ready/Idle boolean inference. Wrong type/missing/empty/overlong becomes None. `P_IDLE` remains raw protocol text.
- `sub_mode` reads only `data.curMode.subMode`, accepting any string of at most 80 UTF-8 bytes, **including the observed empty string**. Preserve an empty value as Some(""); missing, wrong type or overlong becomes None. No enum or relationship to mode is inferred.
- `cpu_temperature_raw` reads only numeric `data.cpuTemp`, converts to finite f64 under the existing JSON numeric representation. Missing/wrong type/nonfinite becomes None. **Allow finite negative and fractional values**: no supported range or integer-only restriction is known. Do not coerce strings, clamp values, add a Celsius label or infer thresholds.
- Omit taskId/desc, both alarms, devTime and all unknown members. Public serialization/debug contains only the three allowlisted fields. Projection never changes the raw response and is not a device-health assessment.

This public type is optional metadata for later integration. No refresh action, runtime panel, read loop, automatic retry or transport extension is introduced here.

## Minimal reuse and ownership

Prefer a tiny crate-private fixed-getter selector with exactly `MachineInfo` and `RuntimeInfos` variants over copying the entire encoder/classifier. Public `start_identity` remains fixed to MachineInfo; public `start_runtime` remains fixed to RuntimeInfos. Share framing and pending classification without exposing arbitrary URL/method/JSON parameters. A runtime wrapper can map the existing classifier's internal result into its own privacy-safe raw response type; preserve all existing identity/parity public behavior.

Expected files: new `app/src/runtime.rs`, library export, new offline `app/tests/runtime.rs` with inline synthetic fixtures; minimal private helper extraction in identity/framing only if useful. Do not edit transport, device_identity, session, GUI or adapters. Coordinate identity.rs ownership before extraction; keep review small. No general request framework or dependency additions are required.

## Synthetic acceptance

All fixtures use invented timestamps/IDs and data, never captured raw bytes/task identifiers. Reviewed implementation uses inline fixtures in `app/tests/runtime.rs`, with a pinned literal request body, independent CRC and length checks, and explicit expected classifications. These replace a separate binary fixture manifest without weakening the byte/correlation assertions; the existing PROTO-003 request fixture separately protects identity compatibility.

1. Exact fixed request member set/order and independent length/body/header CRC checks. Range minima/maxima/overflow. PROTO-003 identity request bytes remain unchanged after any helper extraction.
2. Matching complete runtime-shaped success, empty-data success, and unknown nested data preservation. Synthetic values may mirror public field names and mode but not private capture values. No field presence/range inference from the two real samples.
3. Nonzero error completes, including an invented unknown code; same-ID event and wrong-ID reply do not. Malformed schema before wrong-ID classification, malformed-then-valid, duplicate completion and late-after-abandon follow the same contract.
4. Short/extra-tail/oversize input, wrong profile with recomputed CRC, bad header/body CRC, nonobject/invalid JSON, and numeric code/ID boundaries. Reuse existing inspector fixtures where suitable rather than cloning unrelated tests.
5. Projection cases: raw P_IDLE and an unknown mode, multibyte 80-byte boundary, missing/wrong nested fields, empty/overlong mode, preserved empty sub_mode versus missing sub_mode, overlong sub_mode, numeric zero/negative/fractional temperature, string temperature rejected. Verify absence of units and invented status fields.
6. Private task/alarm/description/time/token canaries stay out of public projection and available diagnostic formatting. Raw parsed unknowns remain accessible unchanged, input bytes unchanged, and receiving any response generates no request or external effect.

Run targeted offline tests plus existing identity/parity regressions if helpers move, formatting and strict Clippy; root integrates the full suite. Review the completed codec before any later synthetic runtime transport packet. A future independent device qualification requires its own short sequence and stop condition; it is not part of this approved offline packet.
