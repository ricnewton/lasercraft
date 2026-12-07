# Offline rectangular frame planning

The shared `framing` module builds a deterministic rectangular plan from explicitly selected rectangles and straight paths. It validates the document, sorts selected shape IDs, unions their existing bounds, and records five corners with explicit closure. The plan retains caller-supplied document identity/revision, speed, return XY, position observation digest/time and connection epoch. Speed is restricted to 80–180 mm/s; commanded power is fixed at zero and cycle count at one.

The plan SHA-256 covers a versioned fixed-order JSON record of all plan inputs and derived geometry. Negative zero is normalized. Position metadata is recorded as caller-supplied provenance; the planner does not verify it or assess freshness. The plan cannot be directly constructed through public fields.

Selected curves, text and bitmap shapes return a type-specific unsupported-shape error. This avoids treating sampled curve layout bounds as a physical guarantee. The planner emits no firmware G-code and does not establish a physical frame sequence, laser state, stop behavior or hardware readiness.

`FrameAttemptReducer` records only local transfer/configuration/stop facts. A configuration acknowledgement remains `ConfigurationAcknowledgedExecutionUnknown`; a stop acknowledgement remains `StopAcknowledgedExecutionUnverified`. Mismatched, duplicate, out-of-order and late events are ignored. Timeouts and connection loss during an active attempt become `RemoteOutcomeUnknown`. No I/O or motion executor is included.

## Shared offline inspection action

`prepare_frame_plan` is available through the shared Controller action dispatcher,
CLI and MCP. It requires explicit `document_id`, `revision`, `selected_ids`,
`speed_mm_s`, `return_xy_mm`, `position_observation_sha256`,
`position_observed_at_ms` and `connection_epoch`. It returns `frame_plan` with
`provenance_verified: false` and `qualification: "offline_only"`. Caller-supplied
position metadata does not authenticate a device observation or permit motion.
No firmware command generation or device I/O is performed.

Attached sessions additionally require the usual `expected_document_id` and
`expected_revision` guards. The plan identity must match that guarded session;
pending text edits and unfinished vectors are refused. Standalone callers supply
an explicit offline identity. The action inspects explicit shape IDs, rather
than implicitly adopting or altering the UI selection. Selected curves, text and
bitmap artwork remain unsupported by this initial rectangular planner.

## Static wire encoders

The protocol module exposes separate pure builders for frame-file negotiation
(`tmpFrame.gcode`), frame/txt configuration (`zip:false`, without normal-job
`operate`), and processing Stop. File-transfer abort remains a distinct route.
They reuse the bounded guest-session command envelope and have independent
synthetic CRC/field tests. They perform no socket I/O, mint no attended review,
and do not establish firmware acceptance or physical stop. Ordinary upload
encoders retain their existing filename and configuration contracts.

## Immutable offline frame job

`frame_job::prepare_frame_job` renders the characterized M1 Ultra planar
rectangle from a `PreparedFramePlan`; it accepts no raw G-code. Its immutable
result retains the exact bytes, their SHA-256 and the original plan digest.
The fixed template commands zero power and one cycle, including all observed
header/tail directives, approach, Z/U/W reset and explicit return movement.
It performs no device I/O and grants no motion authority.

Body coordinates use three-decimal ties-to-even; return coordinates reproduce
Studio's exact-binary `toFixed(3)` ties-away behavior. Output quantization has a
maximum per-coordinate error of 0.0005 mm. Original plan geometry and provenance
remain bound even when different plans produce identical rounded bytes.
Rounded-collapsed rectangles and bounds/return positions outside the
characterized 300×300 mm bed are rejected. Document validation already refuses
out-of-page artwork before it can become an immutable plan.

Four independent native output fixtures cover the square, asymmetric placement,
high precision and differing rounding ties across speeds 80–180 mm/s. The
renderer remains offline-only until retained-owner transfer/configuration,
attended review, placement correspondence and stop/recovery are implemented
and qualified. CLI/MCP expose offline plan inspection and job rendering; neither action
executes the job.

## Shared offline job action

`prepare_frame_job` uses the same explicit inputs as `prepare_frame_plan`. The
shared Controller rebuilds a validated plan from its current document and renders
immutable bytes. The action returns `frame_job` with UTF-8 G-code, G-code and plan
SHA-256, zero commanded power, one cycle and coordinate quantization error.
Its outer result remains `provenance_verified: false` and
`qualification: "offline_only"`. No caller-provided G-code, prepared plan, endpoint
or start flag is accepted.

Attached sessions require both request identity/revision guards and matching
argument identity/revision under the session lock, and refuse pending text edits
or unfinished vectors. Standalone CLI and MCP share the action dispatcher and
produce identical output. Preparation leaves document, selection and edit
history unchanged. This rendering action does not stage or admit a live frame,
transfer a file, or grant motion authority.

## Typed configuration and Stop reply correlation

The shared wire classifier has distinct pending kinds for ordinary config,
frame config and processing Stop. Frame and ordinary config use the same
`/v1/processing/upload/config` route; the pending transaction owner determines
which kind is returned, and a route echo alone cannot distinguish them. Stop
uses `/v1/processing/state`; transfer abort uses `/v1/filetransfer/finish`.
Route-less matching responses remain supported, while contradictory or malformed
echoed routes are rejected. The ordinary upload pump explicitly rejects frame
and Stop kinds instead of interpreting them as ordinary upload success.

These kinds only classify replies for an existing pending transaction. They
neither initiate framing nor establish that a physical command executed.

## Pure frame transfer and Stop lifecycle

`upload::FrameMachine` uses the same private byte-serving core as ordinary
uploads, with a frame-specific policy in `upload/frame.rs`. Construction takes
only an immutable `PreparedFrameJob` and an attempt/connection/channel identity.
Snapshots expose payload bytes and plan/G-code digests rather than archive
labels. Identity binding is local bookkeeping, not an authenticated position
observation or attended motion permit.

Full unique byte coverage and successful peer finish are required before an
explicit configuration effect. Configuration acknowledgement retains the
attempt as `ConfigurationAcknowledgedExecutionUnknown`. An explicit Stop gets
a fresh token and bounded deadline; its acknowledgement retires the local
policy as `StopAcknowledgedExecutionUnverified`. Transfer cancellation uses a
separate abort effect and `TransferAbortedProcessingUnverified` outcome. No
acknowledgement proves physical rest or laser state.

While configuration is still being written, one Stop request can be latched.
`ConfigWritten` records local writer completion; only then may the Stop effect
replace the pending config reply correlation. Late configuration replies cannot
satisfy Stop. The transport adapter must finish the old write without truncation
or replay before emitting this callback and processing its returned Stop effect.
Duplicate callbacks are ignored before clock handling. An early config ACK does
not remove the unfinished writer's deadline. After both local write completion
and config acknowledgement, the previous transfer deadline no longer expires
an attempt waiting for explicit Stop.

Stop during pre-configuration transfer is rejected; transfer cancellation is
available separately. Invalid local commands do not consume clock or pending
ownership. Post-configuration errors, disconnects and ambiguous write outcomes
retire as unknown without retry or revival. Policy retirement requests socket
cleanup; it does not prove that a transport owner has released its sockets.

This module emits pure intents and performs no I/O. Its transport integration
is qualified against local fake TLS peers as described below. Frame-specific
attended admission and the application owner queue remain to be implemented.
It is not an emergency-stop control or a qualified hardware framing feature yet.

## Shared transport pump qualification

The private normal/frame adapter in `transport/upload_session.rs` drives the
existing two-channel pump with typed effects and snapshots. Ordinary upload
entrypoints, archive configuration and evidence capture retain their contracts.
`frame_admitted_synthetic_guest` accepts immutable frame bytes on an already
retained guest instruction session and independently requires a loopback
endpoint, matching address/certificate pin and expected device identity. It
does not admit a live cutter. Fresh identity is checked before file pairing.

`FrameControl` binds commands to one attempt, connection epoch and channel.
Before configuration, transfer cancellation interrupts the file socket and
uses the distinct transfer-abort policy. Configuration atomically checks that
cancel latch before entering its control gate. One Stop may be accepted during
configuration or after its acknowledgement. Config write completion empties
the old writer before a queued Stop installs a fresh transaction correlation;
late config replies cannot acknowledge Stop. No second instruction reader or
automatic reconnect/replay is introduced.

Configuration acknowledgement retains instruction ownership. Completed file
closure is tolerated during configuration, and completed-transfer heartbeats
and the transfer-wide deadline no longer govern the wait for explicit Stop.
Stop retains its own bounded write/reply deadlines. On transport failure the
frame callback receives a terminal snapshot with the policy's unknown outcome;
the terminal control gate is published before that callback. A guard retires
the control handle on every exit after admission, including setup failures.

Fake-peer tests reconstruct the native asymmetric plain G-code fixture and
inspect exact negotiation, frame config and processing Stop requests on the
same instruction connection. They cover Stop ACK, disconnect, timeout, and a
missing config ACK followed by late config and matching Stop replies. These
prove local transport behavior only. Session/CLI/GPUI live frame actions,
frame-specific attended review and expiry checks immediately before config,
physical Stop effectiveness and frame/cut placement correspondence remain
separate implementation and hardware qualification steps.

## Application candidate and shared frame controls

`PreparedFrameCandidate` owns one validated plan and internally renders its
job. Construction cannot accept an independent job or arbitrary G-code.
Its serializable summary binds the document/revision, explicit selected IDs,
plan and G-code hashes, byte length, bounds, speed, return position and recorded
observation metadata. Changing provenance can change the plan hash without
changing rounded G-code bytes. Public summary copies cannot mutate the retained
candidate. The renderer's existing 16 KiB bound is unchanged.

Attached Session actions are `prepare_frame_candidate`, `begin_frame`,
`frame_status`, `stop_frame` and `cancel_frame_transfer`. Preparation and Begin
require current document identity/revision and refuse unfinished edits. Begin
consumes the staged candidate only after device admission succeeds. Stop and
transfer cancellation use attempt identity and connection epoch without a
document guard, so later document edits cannot disable active control. CLI and
MCP forward to this same Session dispatcher; MCP exposes strict typed schemas
without raw bytes, endpoints or caller-provided prepared plans.

The current application frame authority is exclusively an injected synthetic
loopback capability bound to address and certificate pin. The retained device
owner queues a frame alongside its existing read/upload operations, maintains
one active flight and runs the shared pump on its existing instruction session.
Configuration ACK leaves that flight active; Stop or failure retires it. A
separate frame receipt contains candidate metadata and optional typed
`FrameSnapshot` progress instead of ordinary archive/configured labels.

Caller-declared position metadata remains insufficient for live framing.
The observed-candidate attended path below binds a retained-owner observation
and a separate frame review. The synthetic API does not silently enable framing
on a live device or reuse an ordinary cutting permit.

## Retained position observation

`refresh_frame_position` queues the existing placement read bundle on the
current retained instruction owner, with an explicit expected connection epoch.
The exchange refreshes identity and reads the installed head, absolute position
and both laser-point offsets using the established shared deadline, bounded
reply budget and transaction correlation. No motion command is introduced.

After the whole exchange succeeds, the owner extracts finite absolute X and Y
within the characterized 0–300 coordinate range. Missing, nonnumeric or
out-of-range axes are rejected. The private observation binds its owner
generation/token/epoch and an opaque ID to those coordinates. The recorded
`parsed_response_sha256` is SHA-256 of `serde_json::to_vec` of the complete
successful parsed absolute-position response envelope, including transaction ID
and unknown fields. It is not a hash of raw network bytes or a device signature.

The wall timestamp records local request admission. Expiry uses a monotonic
timestamp at that same admission, so time spent queued or reading other bundle
fields counts against the local 300-second maximum age. This matches the
existing placement age limit; it is not a firmware freshness promise.
`frame_position_status` exposes bounded observation metadata and dynamically
evaluated age/owner-binding flags, without the raw reply. Both actions use the
shared attached Session/CLI/MCP path and reject document guards; refresh accepts
only the expected connection epoch, never coordinates or an evidence payload.

A newly admitted refresh makes the previous usable observation unavailable.
Owner/profile replacement, disconnect and admission of known motion-capable
operations invalidate it. An expired record or an old owner completion cannot
become current position authority. Failed refreshes retain an error receipt
after retirement. These observations still do not establish units, datum,
homing or physical stationarity, and do not enable live framing by themselves.
Trusted candidate preparation and attended frame review must use the private
record and independently qualify the remaining physical assumptions.

## Observed candidate and attended configuration admission

The attended path derives its candidate from an owner-created position record.
`prepare_observed_frame_candidate` accepts selected objects, speed, observation
ID and expected connection epoch with document/revision guards. It cannot
accept caller coordinates, a reply digest or a claimed observation timestamp.
The candidate retains the exact private record after motion admission clears
the general-purpose observation cache. Caller-declared offline candidates stay
available for offline inspection and synthetic tests.

A local `LocalAttendedFrameReview` binds the full candidate summary, source,
position observation, epoch, physical setup evidence digest and bounded
lifetime. It has no deserialization or attached CLI/MCP arm action. Ordinary
cut upload authority does not authorize framing. Begin consumes the one-use
frame permit and queues immutable authority; rejection later never restores it.

Immediately before the first framing configuration write, authorization checks
source revision and unfinished edits together with the retained owner,
connection, candidate and monotonic deadlines. The source-to-device lock order
is consistent with preparation and Begin. This is a linearization point:
locks are released before network I/O, and the source may change afterward.
The transport still checks interruption immediately before polling its writer.
An authorization failure sends no frame configuration and retires the attempt.
No automatic replay is permitted after configuration transmission begins.

Stop targets the active attempt and epoch. Source edits or review expiry do not
disable it. A Stop acknowledgement remains protocol evidence, not proof of
physical rest. Physical qualification of datum, units, clearance, path and
return behavior remains necessary before claiming framing is verified on the
M1 Ultra.

## First hardware observation

The [attended square trial](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/framing-attended/physical-square-2026-10-10.md)
confirmed one physical-button-started zero-power square and return, with
operator-confirmed rest/no cutting-laser emission. The installed modal also
instructs a physical button press after framing preparation. Configuration ACK
therefore must not be presented as observed motion. Immediate software Stop may
cancel the prepared state before the operator presses the button.

The retained session rejected a packet/state transition after the observed
cycle (`Protocol` / `RemoteOutcomeUnknown`). The exact rejection is unresolved;
keep the outcome unknown instead of translating the operator observation into
protocol success. Software Stop ACK was observed on a separate first attempt,
with no established motion at that time.
