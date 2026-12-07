# G-ARM-01/02 minimal GUI upload guard proposal

11 October 2026. Source-only contract direction accepted by root after Astra review; implementation remains pending. [APP-003](APP-003-retained-placement-observation.md) approves retained placement, not these arm policies. No build, guest, device or production operation.

## Current APIs and gaps

`SessionHandle::refresh_runtime_connected(expected_epoch)` ([session.rs:1372](../../../../src/session.rs:1372)) queues the exact retained owner; `device_runtime_snapshot()` exposes cached status. `RetainedInstructionSession::read_runtime(timestamp_ms,accepted_at)` ([transport.rs:1142](../../../../src/transport.rs:1142)) reads correlated identity then runtime. `RuntimeResponse::public()` ([runtime.rs:40](../../../../src/runtime.rs:40)) projects only code 0, bounded raw mode/sub-mode and finite temperature; it assigns no readiness meaning.

`connected_read_complete` ([device_identity.rs:2371](../../../../src/device.rs:2371)) checks matching in-flight record, Connected state and epoch before publication. `RuntimeObservation` ([device_identity.rs:265](../../../../src/device.rs:265)) retains completion wall time/identity/runtime, but no private owner token, generation or monotonic expiry. A disconnected one-shot can also populate last_success. Cached last_success is therefore inspection, not admission authority.

`SessionHandle::arm_attended_upload(LocalAttendedUploadReview)` ([session.rs:957](../../../../src/session.rs:957)) checks document/revision/exact immutable candidate and placement; the nonserializable, non-Clone review currently contains only candidate/source/epoch/policy/setup digest/lifetime ([session.rs:553](../../../../src/session.rs:553)). Controller arming ([device_identity.rs:1208](../../../../src/device.rs:1208)) binds endpoint/pin/expected identity/generation/owner/epoch and rejects busy/retiring states. Neither arm nor Begin requires fresh P_IDLE or typed accessory review.

`begin_upload` ([device_identity.rs:1292](../../../../src/device.rs:1292)) atomically takes its matching permit, queues one owner flight and clears frame position. Worker rechecks permit expiry/binding before transfer ([device_identity.rs:1960](../../../../src/device.rs:1960)). Current permit lifetime is positive and≤5 minutes. These existing seams suffice; no new dispatcher/service framework.

## G-ARM-01 proposed local policy

Add one private retained-runtime record, created **only** by successful current-owner runtime completion. Store generation/owner-token/epoch/read-attempt, original admission monotonic/wall anchor, completion time and projected exact identity/mode. Explicitly compare current generation/token as well as existing flight/epoch checks. One-shot reads cannot create this record.

Recommend maximum **60 seconds from read admission**, requiring both wall and monotonic freshness, checked arithmetic/future-time refusal and exact raw `P_IDLE`. This is conservative local admission policy, not a firmware readiness guarantee. Preserve sub-mode for inspection without inventing semantics. Missing/non-P_IDLE mode refuses; temperature supplies no safety threshold.

Clear authority immediately on newer runtime-read admission, failed/malformed/non-P_IDLE completion, identity mismatch, disconnect/retirement, profile/owner/epoch replacement, shutdown or successful Begin. Late completion cannot restore old membership. Arm and Begin validate the same current private record under device lock. Copy its attempt/binding/deadline into the permit; worker rechecks before first application send. After Begin, it uses the consumed proof bound to that flight, not a runtime slot deliberately cleared by consumption. Confirmation never renews the deadline; another explicit successful runtime read is required. Pending/busy is refusal, not cached readiness.

## G-ARM-02 proposed manual policy

Extend the local review with a nonserializable typed `LocalAccessoryReview`: exact `PlanarAccessories`, actual original review time, unchanged-setup assertion and candidate association. Validate against `candidate.summary().context.profile`, requiring explicit planar profile for this GUI physical lane. Neutral offline remains separate.

Use existing [job.rs:18–62](../../../../src/job.rs:18): tuples(75,500,3,2,50)/(100,500,3,4,50), Air Assist Off or Levels with Cut/Score 0–4. The operator explicitly reviews attachment/configuration, attendance, cover/key, baseplate/riser, extraction and Stop access; unknown device facts remain unknown. Installed-head reads do not establish accessories. Transport `read_accessory_settings` exists ([transport.rs:1219](../../../../src/transport.rs:1219)), but adding its owner/controller operation is unnecessary for this bounded manual lane.

Recommend **5 minutes from actual manual review**, fixed wall+monotonic expiry; this is local policy. The opaque non-Clone/nonserializable review privately captures the original local operator action’s wall/monotonic anchors and deadline. Arm consumes that object; it must never reconstruct or renew expiry from a supplied timestamp and the current clock. Changed declared setup/profile/candidate/document revision, placement refresh/replacement/revoke, owner change or operator withdrawal invalidates review/permit through a shared backend binding. Clearing GUI caches is insufficient because attached callers may consume an issued permit. The narrow local withdrawal API must revoke the matching permit/binding without revoking an unrelated newer review. After Begin consumes proof, worker checks must use the consumed binding and fixed minimum deadline, including existing pre-configuration authorization; they cannot rely on a deliberately cleared current slot. Once configuration is sent it cannot be unsent; withdrawal/cancel outcomes must remain truthful. Never extend timestamps by Prepare/Arm/confirmation. Validate in the lowest controller arm path too; digest-only local arming must not bypass these checks.

Permit expiry is the minimum of requested lifetime, original runtime/manual-review deadlines and existing placement/Distance deadlines. Preserve Session→device lock order. Consume typed local review at arm and exact permit once at Begin; failed/uncertain/cancelled transfer does not restore it. Attached callers cannot create review/arm; they may consume only the already-issued exact permit. Use Configure only, no Start opcode or retry.

## Reviewed scope

Root/Astra accepted60second retained-runtime and5minute manual-review policy on11October2026, with original action anchors and shared backend withdrawal as essential corrections. APP-003 first completes retained placement; this guard contract then integrates into the complete native upload journey. No real device action is authorized by this specification.

## Focused proof

Fake peers plus injected clocks: missing/one-shot/wrong-owner/pending/stale/future/runtime non-P_IDLE refuses before upload sends; superseding failure cannot reuse old success; delayed completion cannot revive authority; queue delay crosses expiry and sends nothing. Test exact manual/profile match, unsupported tuples/levels, changed setup, expiry/rollback and no timestamp renewal. Test revision/adoption/disconnect races, lowest-level bypass refusal, attached arm absence, simultaneous Begin one-winner/one-use, cancellation/unknown outcome requiring new review, Configure distinction and no Start bytes. Preserve existing synthetic and placement regression boundaries.
