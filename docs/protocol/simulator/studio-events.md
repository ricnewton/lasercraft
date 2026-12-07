# Studio event adapter — bounded contract

This packet qualifies source-consumed status and position projections, not a full
Studio boot or device lifecycle. The independent state model remains the owner
of processing state. Out-of-band Start/resume and the existing exact PUT
pause/stop operations drive it; no normal vendor Start route is invented.

## Source consumer contract

[events-source-corpus.json](../../../tests/fixtures/protocol/events-source-corpus.json) freezes original-method
execution and 13 byte-range pins. The socket callback sends only outer
`type=response` objects to the command channel; a request event carrying a
matching transaction ID goes to the event channel. This proves that dispatch
branch, not the entire command scheduler or renderer bridge.

The M1 nested dispatcher selects `module`, `type` and `info`. STATUS_CONTROLLER
MODE_CHANGE updates task/mode information. WORK_PREPARED, WORK_STARTED,
WORK_PAUSED, WORK_STOPED and WORK_FINISHED project to the corresponding symbolic
processing states. Stop followed by a late finish stays cancelled and does not
invoke normal completion reporting. Unknown modules/types cause no state update
in the scoped original consumer. LASER_HEAD MODE_REPORT dispatches x/y info as
`autoReportPoint`; the route alone is not the selector at this boundary.

`runtime-infos.curMode` maps P_IDLE, Work.workReady, Work.working, Work.workPause
and P_WORK_DONE to idle/prepared/started/paused/finished. Its observed nested
alarm/description/taskId and devTime fields are present in the simulator using
explicit synthetic values. CPU value 36 has no asserted physical units; virtual
devTime is a synthetic decimal millisecond string, not a vendor clock-format
claim. SIMULATOR-TASK remains the legacy model label; the [caller identity adapter](studio-task-id.md) now preserves an accepted normal taskId through existing event projections. Lifetime remains transfer-scoped.

Original methods run with network, cache/UI/error-modal, logging and task-report
side effects stubbed. Imported state enums are represented by symbolic property
names. JSON object detection and function predicates are scoped adapters. The original renderer callback forwards event.data into the M1 payload
entrypoint. Inter-service transport and the renderer post-message hook remain
stubbed; the complete worker/renderer/extension pipeline is not executed.

## Completed availability — 15 October 2026

The simulator preserves the completion event's P_WORK_DONE projection and its
terminal operator history, while a subsequent runtime getter reports P_IDLE.
The pinned M1 extension's idle guard permits P_IDLE/P_SLEEP/P_ERROR and otherwise
blocks the next upload as busy. Keeping P_WORK_DONE forever therefore prevented
consecutive Studio jobs. This quiescent getter policy is source-compatible model
behavior; the physical device's transition timing has not been measured here.
The repeat-job regression executes the original pinned idle guard and completion
consumer while sending multiple jobs through one actual simulator connection.

## Boundaries retained

Default Lasercraft diagnostics and every existing `/simulator` route retain their
contract. Studio events are intended for explicit opt-in compatibility testing.
A vendor envelope does not turn model timing, geometry, sensor values or task
identity into observed hardware behavior. Full lifecycle outer envelopes require
separate observed evidence; idle captures cannot prove WORK_* event routes.

The startup POST `/v1/parts/control` remains refused: a route, opaque request
length and response shape do not establish its target or effects. Broad settings,
accessory, reset, camera and firmware operations remain unsupported unless a
specific request, result and side effect contract has been established. See the
[startup checklist](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-events-01/startup-checklist.md).

## Opt-in wire adapter and provenance

Run the same standalone process with `--studio-events`. No new host bind or
network route is created. Default diagnostic `/simulator/modelled-status` events
are retained when the flag is absent. In the explicit Studio mode, those periodic
diagnostics are replaced by the adapter; existing model protocol routes remain.
`ready.json.studio_events` records selection.

The bounded [redacted OBS-002/003 extract](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-events-01/observed-startup.json)
retains source hashes, source lines, payload hashes and sampled duplicate counts.
It validates frame length and CRC before decoding JSON. Three matching raw records
per source/direction/route/method/type are sampled before exact-payload deduplication;
those sample counts are not a complete deduplicated event timeline. Timestamp and
transactionId `value:1` are normalized placeholders, not captured literal values.
Startup action/alias/key strings were reduced to lengths; they cannot establish
exact startup operations without source or another bounded allowlist.

| Envelope field | Provenance / implementation |
| --- | --- |
| type=request; method REPORT/NOTIFY; /work/mode or /laser_head/status; params={} | Observed idle/head envelopes. |
| level=notice; STATUS_CONTROLLER/MODE_CHANGE; LASER_HEAD/MODE_REPORT | Observed exact nested constants, independently consumed by original source. |
| mode=P_IDLE, subMode empty, taskId string, timeUse=0 | Observed idle shape; simulator uses empty task label before configuration and the configured caller taskId or legacy SIMULATOR-TASK thereafter; abort/owner retirement clears it. |
| x/y numbers | Observed sample −0.02/−0.04; simulator substitutes its independent model position (initial 10/20). Scale, physical accuracy and firmware bounds remain unqualified. |
| WORK_* type on /work/mode REPORT with mode info | Source-derived payload token, modelled outer route/method/info association; no captured lifecycle envelope claim. |
| timestamp and transactionId numbers | Observed types; deterministic epoch offset + virtual milliseconds and cycling 1..65500 event counter are model policy. Events may share a pending request ID and remain events. |
| timeUse beyond idle; repeat cadence | Model virtual seconds and 100ms head-report interval; no measured firmware timing claim. |

State snapshots are captured before asynchronous sends and checked against the
instruction owner's generation. No pre-admission report is emitted by this model.
Initial reports can be sent before the successful parity response; Studio might
not yet have installed its extension listener. Runtime reads expose current state,
but neither that fact nor the consumer probe proves full startup/listener readiness.
This remains an explicit actual-Studio trial discriminator.

Lasercraft's explicit simulator processing policy configures a fresh UUID taskId
for each normal upload. Its retained instruction session observes validated
WORK_FINISHED/WORK_STOPED envelopes without consuming correlated command replies
or bypassing unsolicited-frame budgets. Completion requires the current upload
identity (attempt and connection epoch), matching event taskId, and a successful
runtime reply retaining that taskId. Idle alone means interrupted; command refusal,
cancellation, and an accepted Stop retain precedence over a late finish event.
The physical-device configuration path is unchanged. This is simulator lifecycle
support, not qualification of physical processing.

For fault testing only, out-of-band `{ "action": "studio_late_finish" }` requires
the flag, exact command fields and stopped model state. It emits a modelled late
WORK_FINISHED without changing state, task, clock or transfer. Original M1 consumer
execution keeps that sequence cancelled. This is not a vendor command or a physical
late-event guarantee. No normal software Start/resume endpoint is added.
