# Adsorption-mat read and startup diagnostics

13 October 2026. The exact admitted request is GET `/v1/peripheral/param`,
params `{"type":"adsorption_mat"}`, data `{"action":"get"}`. The response is
`{"state":"off"}` or `{"state":"on"}`. The pinned M1 getter projects it using
`e.state === "on"`. Descriptor, default GET construction, merging and response
projection execute against actual simulator replies in the independent reference
probe. No production codec/state/oracle is imported.

Presence is explicitly modelled. Reset defaults to absent/off. Out-of-band
`{"action":"adsorption_mat","present":true}` selects present/on; false selects
off. Only an exact boolean and those two fields are accepted. Query exposes
`adsorption_mat_present`. Reads leave all model state unchanged; malformed requests,
extras and vendor writes are refused, and parity remains required. This is a
presence model, not mat power/actuation, detection timing or physical behavior.

The earlier [startup gate corpus](../../../tests/fixtures/protocol/startup-gates-corpus.json) executes the original
activation failure boundary: refusing this getter skips the remainder of that
activation block. Supplying a false result reaches checkResetInterrupt; later
activation was deliberately not executed. The exact new getter removes this
specific refusal, not every startup barrier. Opaque `/v1/parts/control`, broader
config/statistics and other accessory/calibration operations stay refused.

## Sanitized trace schema

`startup_request` trace entries have transaction_id plus tuple schema
`lasercraft.simulator.startup-trace.v1`. They are emitted before request execution,
including refused requests with a valid correlation ID. Before diagnostics, fault
consumption or replies, the transport requires exact integer transactionId in
0..65510 (booleans excluded). Invalid IDs cause generic protocol close 1008, with
no echoed ID, request trace or invented response. The model retains its own ID
guard and route-specific reserved-ID restrictions. A trace entry is evidence of arrival, not admission
or success; correlate the existing request transaction_id/code and refusal reason.

Only machineInfo, runtime-infos, statistics, configs, peripheral/param,
laser-head/parameter and parts/control routes receive the extra diagnostic.
Guest parity and account routes never do. Method values are restricted to
GET/POST/PUT/DELETE. Known peripheral types, get/reset/homing/coordinate actions,
config/user literals and selected config key names are allowlisted. Values outside
those lists record only a redacted flag/type; unknown field names/values are omitted
and counted. Config lists retain at most 32 entries with a truncation count.
These lists are a local privacy/size policy, not a claim all listed requests are
implemented or semantically accepted. The existing request.action diagnostic uses
the sanitized action for these routes and retains model-route action diagnostics.

The 18 October settings extension retains numeric `kv` values for exactly three
supported PUT shapes: a single airassistCut or airassistGrave integer0..4, or
equal purifierTimeout/EXTPurifierTimeout integers1..600. The envelope must have
empty params and exactly alias=config, type=user, and kv. Extra, unknown,
malformed or out-of-range objects remain redacted. These arrival records still
require a correlated outcome; they do not prove execution or physical durability.

For parts/control, link is type-only; a valid data_b64 records decoded byte length
and SHA-256, never raw/base64 bytes. Invalid or non-string base64 is recorded only
as invalid. This fingerprint can distinguish repeated opaque commands without
inventing their meaning. Unlisted request data and config values, account credentials,
parity contents and user profile data are not logged by this schema. It intentionally
cannot recover unknown strings; a new bounded allowlist can follow a real trial
when necessary.

The frozen source02 bundle still contains the preceding fe6c458 simulator and
older trace fields. Root must choose a new immutable source03 after review to test
this getter/diagnostic; do not overwrite source02 or treat its trace as this schema.
See [verification](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-mat-01/README.md).
