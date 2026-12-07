# PROTO-005 addendum: synthetic local three-stage transport

**Approved 10 October 2026 for loopback-only synthetic use.** Root implemented the bounded transport; Astra independently reviewed the refactor and ran all 23 affected transport regressions successfully. This addendum is separate from the [offline runtime codec](PROTO-005-runtime-infos.md). It introduces no real-device runtime capability, ordinary application refresh action or change to the already qualified two-stage identity sequence.

## Fixed API and sequence

`transport::exchange_runtime_local(endpoint: &IdentityEndpoint, credentials, call: RuntimeCall)` accepts only loopback IP endpoints under the existing local transport guard. `RuntimeCall` contains the existing `TwoStageCall` admission parameters plus explicit runtime timestamp and transaction ID. All timestamps/IDs are caller supplied; all three IDs must be distinct and within the existing codec limits. The runtime codec input, admission codec inputs, timing and endpoint are validated before opening a socket. There is no arbitrary method, route or request-body argument.

One pinned TLS WebSocket connection performs at most:

1. Fixed parity request; continue only after a valid matching code-zero reply.
2. Fixed machineInfo request; continue only after a valid matching code-zero reply.
3. Fixed runtime-infos request; return its matching success or terminal failure, then close.

No admission failure sends a runtime request. No failure triggers retry, polling, token persistence, pairing, cloud access or an opaque startup POST. Application-level request counts are respectively one, two or three depending on where the sequence stops; protocol Pong behavior remains as in existing transport.

## Shared bounds and reuse

A private `AdmittedSession` carries the existing live WebSocket, deadline shutdown guard, absolute deadline, unsolicited-message count and successful parity/identity replies. The existing two-stage entrypoints extract their original results and drop the connection at that point; they do not start runtime. Only the new loopback entrypoint continues it.

Preserve the exact leaf-certificate pin and TLS 1.2/1.3 proof-of-key verification. Existing trust limits remain unchanged. One overall deadline of at most eight seconds starts with admission and is **not reset** at the runtime boundary. Existing per-I/O timeouts are bounded by its remainder; the shutdown guard also bounds a peer dripping an incomplete frame. Every stage shares the existing maximum of 32 unsolicited messages, not a fresh allowance per phase. The complete binary message cap stays 65545 bytes.

Runtime parsing uses PROTO-005's pending classifier. Matching code0 succeeds; matching nonzero code is terminal and retains the parsed reply privately. Nonresponse events consume the shared budget. Wrong ID, invalid schema/envelope/CRC/profile/body, text/oversize message, disconnect and timeout terminate; no later stage or automatic recovery is attempted.

## Results and output hygiene

`RuntimeExchangeSuccess` contains the existing admission replies and the runtime response for explicit callers. `RuntimeExchangeError` uses a distinct `RuntimePhase` (Parity/Identity/Runtime) and existing safe StageFailure classification; do not broaden the old Stage enum or alter old error contracts merely to add this path. Diagnostics show phase/failure/code only.

Error raw replies are private fields available through deliberate parity/identity/runtime accessors. On runtime failure, preserve successful admission replies; preserve a runtime reply only when a matching device response was actually received. Do not fabricate raw success/refusal data for malformed packets or timeouts. Public projection remains exactly the codec's optional raw mode/submode/numeric-temperature metadata, without units, readiness or alarm interpretation.

## Verified acceptance and remaining boundary

Synthetic TLS tests verify exact three-request success, runtime refusal/malformed/wrong-ID/disconnect termination, explicit raw-data access with redacted Debug, shared 32-event exhaustion, admission failure stopping after one/two requests, invalid preflight before connection, incomplete-frame drip timeout, and one admission-to-runtime deadline (90 + 90 + 120 ms delays against a 250 ms total budget). Existing two-stage, pin/key verification and transport regressions continue to pass. Tests use public local fixtures and synthetic credentials only.

This implementation deliberately has **no explicit-IP runtime entrypoint**, private runtime qualification example or GUI/CLI/MCP runtime action. Independent runtime acceptance/prerequisites remain unknown. A later bounded qualification needs a separately scoped explicit endpoint path and review; it must preserve this sequence/budget and stop without copying unexplained startup commands. This addendum is neither hardware evidence nor permission to infer Ready from P_IDLE.
