# Engine

The engine is everything below the GUI, CLI and MCP adapters: documents,
planning, jobs and the device. This page is the target design (issues #46, #47
and #151) and the order we get there in. The second half records the runtime
seams that exist today.

## Services

`SessionHandle` is the one client API. Its state is split by owner; each
service is a module under `src/session/` holding its state struct and the
`SessionHandle` methods that use it.

| Service | State | Commands |
| --- | --- | --- |
| Document (`document.rs`, `workspace.rs`, `sheets.rs`) | `DocumentState`: active controller, revision, saved baseline, path, unfinished shape/text edits, processing clipboard, parked projects, project persistence | editing, selection, history, text, clipboard, sheets, projects, save/open/export |
| Job (`job.rs`) | `JobState`: upload and frame candidates, ordinary selection and estimate, placement, upload/frame reviews, marking, mark area, Distance | prepare/arm/begin upload and frame, ordinary process, estimates, marking, mark area, automatic and manual Distance |
| Device (`connection.rs`, `firmware.rs`, `crate::device::DeviceService`) | `DeviceState`: discovery and firmware catalogue; `DeviceService` owns the connection, settings, runtime, transfers and firmware install | discovery, guest configuration, connect/disconnect, settings, runtime, firmware |
| Library (`library.rs`, `material_sync.rs`) | `LibraryState`: preferences, material downloads and provider, network services | preferences, material library |

**Machine boundary.** Session services drive the device through the
`Machine` trait (`src/machine.rs`): capabilities, connect/disconnect and status
snapshots, frame, job submission and processing control (pause, resume, stop),
and settings. `DeviceService` is the xTool M1 Ultra implementation; the wire
protocol, codecs and transport below it are the `lasercraft-xtool` crate
(`crates/xtool`). Tests drive the same implementation against the simulator
through the in-memory connector.

A cross-service rule lives in `SessionState` (for example head motion
clears placement, prepared jobs and the prepared preview together).
`session.rs` keeps construction, request dispatch and shutdown; `server.rs` is
the local socket for attached CLI/MCP clients.

**Locks.** Business state sits behind one mutex reached through
`SessionHandle::state()`. It, the device State, discovery state, resource
ledgers and transport cells are `parking_lot` mutexes, which never poison, so
no engine code sees or handles a poisoned lock. A panic is a bug, not a state
to recover from: the worker that catches it records a sticky failure and closes
its service's admission, and cleanup (clearing a running flag, failing a phase)
is ordinary locked code. The engine never validates or rolls back the state
the panic left behind.

## Actor and snapshots (target)

One engine task owns `SessionState` with no shared mutex. Adapters send
`Command`s through a bounded queue and get a reply future. After each command
that changes state, the engine publishes an immutable `Arc<Snapshot>` with a
sequence number, bound to the document id and revision and the connection
epoch, through a `tokio::sync::watch` channel, plus typed `Event`s (upload
progress, marking points, notices) on a broadcast channel. Device I/O runs as
Tokio tasks that report back as internal commands; there are no per-feature
worker threads or custody ledgers. Session service work already runs that way
(see Shutdown).

The GUI subscribes once: a GPUI task awaits `watch::Receiver::changed()`,
stores the latest snapshot in `Studio` and calls `cx.notify()`. Panels render
from the snapshot and mutate only through `Command` (the "one way in" rule in
the UI framework review).

## Shutdown

One path: `SessionOwner::shutdown(limit)` cancels the session's root
`CancellationToken`, then interrupts and joins device workers and waits for
session work, all within `limit`, and returns `ShutdownIncomplete` naming what
did not finish (session work, device); that work is left detached and a later
call waits again. Device work goes first, so motion, measuring and marking stop
even while a session service is blocked. A device without a session shuts down
through `DeviceOwner::shutdown(limit)`, the same device step, which also
returns the final connection snapshot; there is no client-side device shutdown
and no separate device budget. The root is created with the `DeviceOwner`
(built first and moved into the session). The device runs one worker
thread at a time (`device/owner_work.rs`) under its child token; a worker that
panics closes admission, and every later join refuses with `worker_panicked`.

Session work (`work.rs`) runs on a Tokio runtime the `SessionOwner` owns. Each
service (estimate, preparation cancellation retry, firmware, material,
discovery, crash-recovery autosave, workspace save, the command queue) is a
`Service`: a child of the
root token for admission and a `TaskTracker` for what is running. Blocking work
(estimates, file IO, provider HTTP, discovery scans) runs through
`spawn_blocking` on the tracker; a caller-thread call (a material provider
call, a discovery select or trust pipeline, a firmware job) holds a `Claim`,
which is a tracker token plus its own child token, so the service is busy and
shutdown waits until it returns. Firmware jobs and material provider calls get
their claim token as their cancellation, so one root cancel closes every
admission and cancels every cooperative call. A panicking task records a sticky
`WorkerPanicked` (a provider panic `ProviderPanicked`) and cancels only its own
service token; shutdown reports it. Shutdown closes the trackers and waits on
them from the runtime while the caller waits on a channel with the deadline, so
it never holds a business lock while waiting; `SessionOwner` Drop then shuts
the runtime down in the background, leaving any still-running blocking call
detached.

User-scoped cancellations stay plain flags, not root children. Process
preparation runs on the caller's thread, which shutdown cannot join; it already
stops at shutdown through the `session_work_closed` fence (a root child) and
the device connection going down. Automatic distance runs on the device
connection worker, which the device step interrupts first; its revoked flag is
shared with marking through `lasercraft-xtool`, so a token there would add a
dependency and change every motion loop without closing a gap. `SessionOwner` Drop runs `shutdown(SHUTDOWN_LIMIT)`
once; no inner Drop waits again (`DeviceOwner` Drop runs its own bounded
shutdown only when it was never part of a session). A test holds a provider
call open and checks that shutdown and Drop return within the limit.

## Increments

1. Done: `DeviceIdentityController` renamed `DeviceService` (`src/device`);
   `SessionHandle` has named fields; `SessionState` split into the four state
   structs; methods and the socket server moved into service modules.
2. Done: releasing the state lock publishes a sequence-numbered
   `Arc<EditorSnapshot>` (shared document, vector state, metadata) on a
   `watch` channel whenever the document, its guards or the Vector state
   changed. `SessionHandle::editor()` reads it without the lock; the GUI editor
   and object tree subscribe, and the document poll and editor snapshot busy
   paths are gone. Command admission still try-locks until the actor.
3. Done (#151): one shutdown path, `SessionOwner::shutdown(limit)`, driven
   by one root cancellation token (see Shutdown); the client-side
   `shutdown_session_work`/`shutdown_device` entry points are gone and one
   Drop limit covers the whole session. Every engine lock, business State
   included, is a `parking_lot` mutex, so shutdown and cleanup never handle
   poison (see Locks). The device-only drain and its 9 s budget
   folded into `DeviceOwner::shutdown(limit)`, and session shutdown now stops
   device work before joining session services.
4. Done (#271 removed the 100 ms poll loop): releasing the device State lock publishes a sequence-numbered
   `Arc<DeviceSnapshot>` (connection, runtime, settings, simulator authority,
   the upload, frame and processing attempts and the retained runtime
   admission) on a `watch` channel. Changes made outside that lock (worker
   custody, the processing monitor) republish through a weak `DeviceNotifier`;
   a worker counts as finished once its work returns. `SessionHandle::device()`
   reads it without a lock, and `runtime_admission_review()` reviews its
   admission at the current clocks. Releasing the session lock also publishes
   an `Arc<JobSnapshot>` (upload candidate, prepared viewer, operator
   observation and the local upload and frame review bindings, with the editor
   metadata they pair with); `SessionHandle::job()` reads it without a lock.
   The GUI subscribes to both: settings, simulator authority, processing
   status and the upload connection binding are applied per device
   publication, the device card and GUI connection reads use the snapshot,
   and the job review bindings (local upload and frame reviews, the frame
   queue, operator observation and the shared viewer) run on device and job
   publications.
   Preparation acceptance, viewer control, Begin, Back, review, frame
   preparation and Process admission read the published job and editor
   snapshots, so their busy retries, the ordinary-preparation retry ticket and
   the pending Process admission are gone. The locking
   `device_connection_snapshot()` stays for verification tooling and tests.

   Command queue (first slice): `SessionHandle::submit` and `submit_history`
   hand a document command to one engine thread (`command_queue.rs`) that
   applies commands in submission order under the session lock and returns a
   `Queued` reply. A command submitted while nothing is queued and the lock is
   free runs at once on the caller. A reply is delivered only after the lock
   is released, so it never arrives before its editor publication, and each
   queued completion bumps a `watch` counter the GUI subscribes to and polls
   its replies on. `Queued::cancel` (Escape, a replacing click) drops a
   command the engine has not started; the check runs under the lock. When the
   owner has shut the queue down, commands run on the caller as before.
   Selection-bound editor commands (select, group, delete, flip, move,
   align, distribute, rename, Process mode), Undo/Redo, numeric transforms,
   Output, bitmap settings, project rename, settings Copy/Paste, project
   switch/new/close and sheet actions and their dialog reads use it; their
   busy retries, deadlines and attempt counts are gone. The editor snapshot
   carries the processing clipboard status. A text edit's release is queued,
   so Delete or Close that continue after it follow it in order. File choice
   checks its guard against the published editor state. Window close reads
   its project tabs, marked geometry and close readiness through one queued
   review; it stays on the 100 ms loop only while it waits for the user's
   Save/Discard answers and the workspace save. The one-shot edits that
   refused with "busy; retry" (processing, Fill and Cut settings Apply,
   Polygon/Star parameters, layer and priority, ordering, visibility, object
   tree edits) queue too, and their replies apply in submission order; Fit
   view reads the editor snapshot. The editor snapshot also carries the sheet
   and project tabs, so rendering takes no lock.
   The job snapshot also carries Mark area, Distance, the ordinary Process
   selection and the recorded estimate, and the device snapshot the Mark
   area and Distance wire progress; each delivered capture point bumps the
   wire's point count, so it publishes. On each device or job publication the
   GUI queues `reconcile_job` (a lost owner fails an attempt, points move
   from the mailbox into the draft, a stale estimate retires) and applies the
   published state; the Mark area admission wait retries on publications
   until its deadline, and the Process estimate renders from the snapshot.
   The window has no poll loop: a 100 ms clock runs only while something
   changes with time (job clock, placement ages, a connected device's
   passive reads, the firmware dialog, IP search) and stops by itself.
   Adapters follow the same channels: the session socket's
   `watch_snapshots` stream writes each republished snapshot's sequence,
   and MCP turns it into `notifications/resources/updated` (#288).
5. Done (#46 closed 6 Dec): session services run as Tokio tasks tracked per
   service under the root token, and the device worker registry is one
   tracked worker (see Shutdown). `SessionState` stays behind its lock: the
   command queue already serialises commands, so moving state into one task
   is not planned. MCP clients follow the snapshots through resource
   subscriptions (#288); a separate event channel waits for a consumer that
   needs more than "this snapshot changed".

## Runtime seams today

25 October 2026. Campaign implementation decision, reviewed by Astra against
baseline b7db53f9. This records the intended boundaries and the implemented increments below.
Full engine ownership, controlled time and feature qualification remain open.

The root library already contains document, planning, session and device logic
without GPUI imports. Keep the standard package layout. The `desktop` feature
owns GPUI dependencies and the native executable; `--no-default-features` builds
the library and CLI/MCP adapters. The independent simulator uses the same feature
name for its optional native operator view. Defaults retain native launch behavior;
a headless simulator build explicitly refuses a GUI launch before networking.

Dependency isolation is the first increment, not complete engine ownership.
The next boundary must own command admission, publication, cancellation and all
worker joins. Keep document editing and device execution as distinct controllers.
Extract the local attachment server from session orchestration. Shutdown must
close admission, interrupt clients, cancel pending work, and report incomplete
termination rather than claim success on a timeout. A panic closes admission;
it is never reported as Busy or a fabricated empty snapshot.

Retained production transport needs injectable wire I/O, interruption and time
beneath serialization/correlation. One-shot semantic runners are not integration
proof. Snapshot publication needs a sequence plus document and connection binding.
Construction for tests must explicitly select isolated storage and transports;
never restore an owner profile or fall back to network discovery.

The independent simulator host will own existing session generations, two-role
retirement, transfer flow, instruction dispatch, operator gates and events. Both
memory and standalone TLS adapters must use it. Peer closure must release owners
even while an instruction is gated. Machine time, protocol timeouts and delayed
replies must all be driven or explicitly reported as uncovered. Bounded queues,
consumed fault receipts and third-corpus checks are required before harness claims.

The first proposed wire slice is settings read/write: before-write refusal,
after-effect missing ACK, wrong ID, stale publication, cancellation, and successful
next action. Assert exactly one side effect after a missing ACK; never retry an
uncertain write. Retain actual TLS tests for framing and OS timing.

### Implemented incremental seams

The local attachment server now owns client handles and interrupt sockets. Its
final stop observation is the client admission boundary; admitted requests drain
exactly once. Idle/partial clients are interrupted and joined. Already admitted
work and notification callbacks may still delay teardown. This is not a complete
application shutdown supervisor.

The simulator host now shares protocol/session/transfer/operator semantics across
TLS and bounded in-process frame peers. Shutdown and task failure are explicit;
forced abort is an error. Output backpressure has a cancellation-safe pending-send
receipt. The memory surface is frame-level; production byte-stream integration is
next, retaining Tungstenite and PendingBinaryWrite beneath real protocol handlers.

Production socket control has been separated from protocol I/O. The I/O control
handle owns interruption and timeouts and is shared by generation-scoped registry
slots and watchdogs. Interrupt implementations must be prompt, idempotent and
non-reentrant. TCP/rustls and real deadlines remain the concrete implementation.

Byte-stream construction now sits below common Tungstenite/admission logic. One
controller dependency covers disconnected identity/runtime reads, retained owners,
file roles and firmware recovery probes. Default constructors supply TCP/TLS;
explicit connectors confer no simulator or physical authority. Firmware probing
preserves its scoped old/target version checks and unknown-outcome state.

Explicit SessionDependencies selects device controller, fonts and ancillary
network access. A fresh injected controller plus Disabled services starts without
application restoration or online materials; discovery/certificate selection and
firmware catalogue/download refuse before network work. Passing an existing
controller imports its state/workers and is not a hermetic reset. Storage and
execution scheduling still need their own narrower interfaces. Explicit fonts now
bypass ambient discovery entirely: the shared initializer accepts the supplied
registry, while only the ordinary default constructor selects the host provider.
Tests observe the real provider entry to reject hidden default construction.

The next controlled-time vertical is retained admission, idle heartbeat and
missing-pong retirement. Use one per-engine clock domain for timestamps, I/O waits
and deadline leases. Disarm must synchronize with firing so no late interrupt can
reach a replacement owner. A paused Tokio runtime must be explicitly owned by the
test driver; synchronous workers cannot block that driver. Driver watchdogs remain
real-time infrastructure bounds. Upload, shutdown polling and other deadline
families remain gaps until explicitly migrated and tested.

The first runtime bundle and owned deadline leases are now implemented for
retained admission and idle heartbeat. Connectors explicitly opt into controlled
time and retain its Arc; default TCP refuses it. Unconverted workflow entrypoints
refuse controlled time before enqueue/send rather than compare clock domains.
System-time production behavior is verified against actual TLS and adapter tests.
The independent harness now owns a paused Tokio runtime and timed memory byte I/O.
An explicit driver advances simulator and protocol time together. A blocking-task
lease inhibits Tokio auto-advance; timer registration and read receipts establish
specific pending operations, not general scheduler quiescence. Infrastructure
watchdogs remain real-time. Output holds carry activation, connection and
generation receipts so an old hold cannot certify a replacement owner.

Settings reads and edits now use that domain through real controller admission, serialized
requests and independent simulator responses. Exact timeout, wrong ID, duplicate,
late response, refusal, cancellation and next-owner recovery are exercised.
An independent dropped-write-ACK fault applies the write once and continues
serving heartbeats without acknowledging it. Exact timeout retains an unconfirmed
write; explicit next-owner readback observes the effect without replaying the PUT.
Other unconverted operation entrypoints still refuse controlled time. The broader
clock migration and persistence/event/execution boundaries remain incomplete.

Simulator delayed replies retain their pinned deadline while selecting lifecycle
notification. Closing an owner or host interrupts delay without advancing time;
ordinary live replies retain their exact deadline. Route-scoped one-shot malformed
and Close faults are bound to the admitted owner and recorded when fired. These
are independent fault fixtures, not production protocol decisions.

Estimates and contended preparation cancellation cleanup run as session
service tasks (see Shutdown). The cleanup task holds only weak state, retries
the lock off the caller and stops when its token is cancelled; GUI
cancellation never waits for the Session mutex.

Shutdown also fences ordinary Process admission, reservation
and final publication as well as estimates. Closed ordinary preparation returns
`session_work_closed`. Document edits, other preparation APIs and device transport
remain separate. Caller-owned compilation may still drain, so this does not yet
claim bounded termination of every engine activity.

Passive Hardware Position now uses the same injected monotonic domain for
admission, transport deadline, completion and freshness. Exact freshness and
acceptance boundaries are independently tested with held replies and next-owner
recovery. Finite signed observations do not grant motion or placement authority.
The complete five-read FramePosition bundle now uses the same injected clock,
one eight-second admission-relative deadline, and a five-minute observation
lifetime shared with retained placement evidence. Read-only placement review uses
that domain plus existing wall-clock metadata constraints. Physical placement
adoption, motion and upload authorization remain explicitly system-clock gated;
readable observations do not grant those capabilities.

Retained device connection threads now have an owned registration/handle registry.
Their execution context carries services and state, but cannot retain its own
external runtime owner. Transport retirement revokes authority first; public
connection projection remains Disconnecting until the actual hook/capture tail
finishes. Connect then reaps a finished handle before admitting a replacement.
State-to-registry lock ordering is fixed; joins occur outside both locks.

Device shutdown cancels the root token even when State is contended, interrupts
retained transport, and waits for actual completion until its deadline,
retaining unfinished handles for a later retry. Existing synchronous interrupt
providers must return promptly; owner Drop leaves anything still running
detached once the limit passes. Panic is
reported, closes admission and remains a sticky shutdown failure. Firmware
acceptance observes the fence before durable receipt/profile publication.
Disconnected Identity/Runtime reads now share this capacity-one registry. Their
public state remains disconnected with a pending read through actual thread
termination, rather than reporting a fictitious disconnect. Profile replacement,
connection and firmware-probe admission respect that pending tail. Spawn failure
releases its registration; runner/callback panic closes admission. Shutdown drops
its State guard before joining.
The legacy synchronous read provider has no external interrupt hook, so injected
callbacks may still run past the shutdown limit, detached. Firmware recovery probes now
also reserve and join through this registry. Their existing firmware phase remains
unchanged through the thread tail, while pending Firmware prevents a new probe,
connection or identity acceptance. Native acceptance availability follows the same
pending state. Spawn failure preserves the prior result for retry; worker panic
closes admission and reports an unknown firmware outcome. The synchronous probe
connector cannot be forcibly interrupted.

Project saves now receive an explicit Session-owned staged persistence dependency.
The shared algorithm writes all bytes, syncs the stage, then commits by final
rename. The filesystem implementation owns cleanup of uncommitted stages; test
wrappers fail partial writes, sync and pre-rename commit without replacing the
production algorithm. Failed saves preserve document metadata/history and permit
same-session recovery. The dependency survives project transitions. Callbacks
are synchronous under the Session lock and must not reenter it. Crash durability,
parent-directory sync, cleanup failure and broader storage services remain gaps.

Explicit retained Runtime reads now use the injected clock across identity and
runtime-infos requests, their shared eight-second acceptance deadline, completion
and the original sixty-second freshness window. Independent route-scoped late,
wrong-ID and malformed faults bind exact owner/request receipts. Tests cover both
request phases, cancellation and recovery; fault waits reject historical requests.
Generic/disconnected Runtime and physical review arming remain system-time-only.
Wall timestamps are metadata, not a substitute for monotonic deadline accounting.

Firmware catalogue checks, verified-cache restoration and downloads run one at
a time as firmware service tasks. The job's claim stays busy through the task's
tail, its token is the job cancellation, and admission shares the Session
publication fence with update admission. Network-disabled construction still
refuses provider calls. Already-admitted filesystem effects may finish, and
blocking HTTP/storage may outlive the shutdown limit, detached; cache writes are
not cancelled transactionally.

### Prepared playback clock

`Controller::begin_prepared_preview_with_time` retains one explicit `PlaybackTime`
provider for a prepared preview. The ordinary constructor and Session path use
`SystemPlaybackTime`. Snapshot reads derive progress from the unchanged elapsed
anchor; only a command changing motion reanchors after settling. This removes the
observed split-read completion discrepancy without an epsilon or device authority.
The supplied clock must be monotonic and return promptly; arbitrary provider
blocking/panic and whole-Session clock injection are outside this seam.

The [controlled playback packet](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/engine-reliability-20261025/playback-controlled-main/main-report.json)
pins the source-derived planar timeline,100×100 public Controller workflows,
clock ownership checks and original failing precision reproducer. It does not
qualify native playback, all geometry kinds or universal floating-point accuracy.

### Session work shutdown

`SessionOwner::shutdown` cancels the root, retires a cancelled preparation
candidate under the State lock (waited for until the deadline), then waits for
the service trackers. `ShutdownTimeout` is not a quiescence receipt: unfinished
tasks and claims stay tracked and a later shutdown waits again. Sticky worker
and provider failures remain errors. Material cancellation is a token:
cancelling it is lock-free and wakes a provider blocked in `wait_cancelled`.

Shutdown does not kill HTTP/provider/storage calls, cancel caller-owned
compilation, or roll back already-admitted writes. Production material HTTP can
occupy two 15-second calls with a cancellation checkpoint between them.
Document editing remains a separate contract.

### Device worker resource custody

Device `OwnerWork` now keeps pending registration, exact thread handles, joining
receipts and terminal failure metadata in one `parking_lot` mutex. This is a
resource ledger, separate from device business State. A panic while holding a
custody guard closes admission permanently before unlocking. Cleanup can still
drain exact resources; it does not resume admission.

Registration drop only retires its permit, because callers can hold State then.
Spawned-handle installation and all joins occur outside State. An admitted spawn
retains custody even if closure races installation. Each actual join receives a
fresh completion cell; that result survives registry contention and concurrent
reaping. Cancellation callback panic cannot bypass the attempted terminal drain.
Original invariant-failure evidence and two defects caught during implementation
review are retained in the [custody packet](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/engine-reliability-20261025/device-owner-custody-main/main-report.json).

The subsequent external-owner migration below repairs the reproduced final-client
self-destruction path and separates Session resource custody as well. No new
transport or motion authority is added.

### External lifecycle owners

`SessionOwner` and `DeviceOwner` are the sole non-clonable lifecycle owners for
an engine instance. They are neither Send nor Sync: a Send worker closure cannot
capture an existing owner and transfer that owner's final destruction onto its
owned worker. Construct and retain the owner in the calling thread's application
scope, and obtain clonable command clients with `client()`. Studio retains its
SessionOwner in the foreground. SessionDependencies transfers a DeviceOwner into
SessionOwner. All ten former public SessionHandle constructors and all six former
public DeviceService constructors move to their corresponding owner;
there is no compatibility owning-client constructor or hidden global owner.

Clients retain business state and the service tokens and trackers, and cannot
shut the session down. SessionOwner destruction cancels the root token before
waiting for any service, interrupts device work, then waits for session work
within one `SHUTDOWN_LIMIT`.

Owner destruction never blocks past the limit on noncooperative admitted work
or a held business mutex; such work is reported and left detached.

Surviving clients cannot reopen closed services. They may retain business state
and its application-storage lease; document editing and SessionServer ingress are
separate lifetimes. In Studio, owner destruction precedes server destruction, so
service drain does not imply that all previously admitted document requests have
already completed.

A synchronous material provider call runs outside State on its caller. Its
caller-held claim fences publication and retires on return or unwind.
ProjectPersistence callbacks instead run under State and must not reenter Session
APIs or await Session-owned work, including dropping a lifecycle owner. That
explicit callback contract differs from the material-provider contract.

[Exact-source root qualification](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/engine-reliability-20261025/external-owner-main/main-report.json)
passed 877 core tests, the public owner/lease/trust/frame regressions, 154 integration
tests, four compile-fail checks, formatting, strict Clippy and the workspace build.
REL-061 is repaired for the reproduced final-owning-client self-destruction and
poisoned resource-custody defects. Full workspace and final repeated-corpus gates
remain separate; this does not qualify whole-engine bounded shutdown, every
callback/resource lifetime, native interaction or physical operation.

### Discovery work ownership

The discovery service owns scans and the synchronous select/trust pipeline, one
claim at a time (`discovery_busy`). Cached queries survive closure, but new
mutations return `session_work_closed`. Certificate observation, storage,
configuration and connection each check admission separately. Already-admitted
effects may finish after close. Public `DiscoveryController::start` is removed;
guarded Session actions use crate-private owned startup.

### Owned workspace persistence

The workspace save service runs one workspace-recipe write at a time. `begin_workspace_save` admits a validated recipe and returns an opaque per-owner ticket; `poll_workspace_save` reports that exact result once the write has ended. Dropping a UI close intent or ticket does not abandon or roll back an admitted write. A save is pending until its ticket has a result, and a pending save refuses another save. The UI still checks unchanged tabs and closability before accepting success; an old result cannot satisfy a newer close intent. Shutdown fences admission with the other services and drains outside business locks. Noncooperative storage may delay the wait until the shutdown limit.
