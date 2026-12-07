# PROTO-005 addendum: explicit one-shot runtime qualification

**Approved implementation/experiment packet, 10 October 2026.** Root and Astra agreed this bounded follow-up under the owner's existing read-only device authorization. It extends the reviewed [local three-stage harness](PROTO-005-local-transport.md) with a distinct explicit endpoint wrapper and private-input example. It is not evidence of successful independent runtime access and does not add runtime polling to the application.

## API and preflight

Factor the existing local runtime exchange into one private implementation parameterized by the existing EndpointScope. Keep `exchange_runtime_local` loopback-only. Add a separate explicit `qualify_runtime_once` using the existing QualificationEndpoint and strict qualification preflight: literal IP/socket address, exact Origin `atomm://renderer`, valid fresh UUIDv4, nonzero expected leaf pin, valid codec timestamp/ID ranges, distinct IDs and positive bounded timeouts with total at most eight seconds. Validate all three requests and endpoint before the socket is opened.

Preserve exact-leaf pin trust and TLS proof-of-key, frame/message limits, one absolute deadline and the shared 32-unsolicited-message budget. The explicit wrapper uses exactly the local harness's sequence and result handling. Existing identity-only and parity→identity qualification APIs retain their behavior and request counts.

## Private example

Provide `runtime_qualification` with one required local private profile path and a separate **required** new raw-output path argument. This experimental entrypoint requires a private evidence destination; it does not make evidence capture optional. Read the existing OBS-010 profile schema: ip, port, leaf_sha256, origin, user_id, user_key, timezone, token. Do not require copying credentials again, changing profile permissions, or supplying secrets through environment/IPC/MCP fields. No generic configuration override for method, route, request body, headers or device commands.

Use the established bounded regular-file/private-permission/no-symlink loader and fixed error strings. Generate a fresh cryptographically random UUIDv4 and fresh epoch-millisecond timestamps locally, using distinct IDs **1, 2, 3** and fixed **3-second connect / 3-second I/O / 8-second overall** limits. Invalid profile/arguments/randomness/time generation must fail before any application request; invalid profile and raw-output preflight fail before a socket.

Reserve the private 0600 temporary file before network activity using the existing no-overwrite helper. Save deliberate parsed replies privately, including admission replies and a matched runtime refusal where available. A runtime timeout may retain successful parity/identity replies; do not fabricate a runtime reply. Final storage failure must not mask the network outcome or trigger another call. Preserve existing output races/no-overwrite behavior. A missing raw-output argument fails before network activity. If no parsed reply is received, report no_reply and remove the unused reservation; do not fabricate an evidence reply.

Print one redacted JSON outcome: status, phase, optional device code, and existing PublicIdentity/PublicRuntime projections when a supported success exists. Runtime fields remain raw mode/sub_mode/cpu_temperature_raw, without units, Ready or safety claims. Report storage outcome separately. Never print profile/path contents, endpoint, pin, UUID, user/account/key/token, vendor message, task ID, alarm text, devTime or unknown nested response data. Both success and error diagnostics must remain redacted. Full private evidence is only available at the operator's explicit output destination.

## Exact experiment and stop condition

One connection sends parity; only matching code0 permits machineInfo; only matching code0 permits runtime-infos. Stop after its success/refusal/failure, or any earlier failure. No automatic second connection, retry, pairing/status polling, credential refresh, keepalive application command, startup POST, processing or physical action. WebSocket protocol Pong remains part of the existing transport behavior.

After synthetic tests and review, root may run the example **once** using the already approved OBS-010 owner profile and known certificate pin/endpoint, with a new private evidence destination. Capture binary/source identity, invocation time, elapsed duration and outcome without disclosing secrets. Success, refusal and timeout are all completed experimental outcomes; each ends the attempt. Do not silently append this request to a prior completed qualification or claim status support before its result is observed. Any later repetition is a separate explicit operation, not a fallback hidden in this one.

## Acceptance and ownership

Root owns wrapper/example changes and the actual experiment; Astra reviews. Focus new synthetic subprocess tests on the new public/private boundary: successful three-command sequence; parity refusal with one request; identity refusal with two; runtime refusal/timeout with three; preservation of appropriate partial raw replies; safe projected output and secret canaries absent from stdout/stderr; invalid explicit configuration with zero network. Existing tests of the shared private I/O helper remain authoritative for its unchanged reservation/permission/no-overwrite behavior; retain a representative new-example storage-failure check so it cannot hide a completed network result.

Run existing local three-stage and two-stage regressions after factoring, including wrong pin/key proof, shared deadline/drip and event-budget checks. Run new example tests, formatting and strict Clippy, then root's integration gates. Ordinary tests use synthetic loopback endpoints and profiles only. No runtime GUI/CLI/MCP action or private-profile discovery is added by this packet.
