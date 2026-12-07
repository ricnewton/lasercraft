# Prepared upload candidates and attempts

The upload backend uses the existing retained instruction owner. It does not reconnect or authenticate a second instruction connection. One accepted attempt consumes that owner, opens its associated file channel, refreshes expected identity, services the bounded upload protocol and heartbeats, then retires both sockets.

## Candidate identity

`PreparedUpload` owns an immutable archive and an `UploadCandidateSummary`. Construction packages the supplied compiled G-code with the existing single-laser archive builder, then computes archive and G-code hashes. A candidate also records its opaque ID, document identity/revision and explicit planar context. Callers receive summaries; automation cannot supply arbitrary archive bytes or a path to Begin.

The shared session captures the guarded document, reserves one build token, compiles outside its lock, and rechecks document identity/revision and unfinished input before publishing. A token reservation releases on errors and compiler unwind. Failed or stale preparation preserves the previous candidate. The session consumes a stored candidate only when Begin is admitted; preparation and device actions never enter document history.

Attached CLI and MCP use the same `prepare_upload`, `begin_upload`, `upload_status` and `cancel_upload` actions. Preparation and Begin require document guards. Status and cancellation reject document guards so replacing or editing the document cannot disable attempt cancellation. Request arguments cannot supply an archive, a file path or a qualification capability. The attached CLI/MCP journey is tested through actual subprocesses and a pinned TLS fake peer, including archive reconstruction, stale admission, cached status and cancellation after edits. GPUI uses the same preparation/Begin/status/cancel APIs, with setup frozen during pending Begin, local connection-change repaint and cancellation independent of preparation. Headless UI state tests cover these guards; the visible native journey and real hardware submission remain unverified.

## Attempt lifecycle

`DeviceService::begin_upload` checks candidate arguments, connection epoch, owner availability and upload qualification under one device-state lock. It queues immutable job ownership to the same connection worker. Only that worker reads the sockets. Progress is bounded and published only for the matching flight and generation.

`UploadAttemptSnapshot` carries the attempt/connection identity, candidate summary, completion policy, phase, sent/covered byte counts and typed outcome. Transfer completion, configuration acknowledgement and physical execution are separate facts. A configured outcome is never Ready, Started or a completed cut.

Cancellation is guarded by attempt ID and connection epoch, independently of document revision. It can interrupt file opening/writes while preserving the instruction channel for the bounded transfer-abort exchange. Cancellation does not prove physical stop or remote rollback. Disconnect/shutdown cancels a still-queued attempt as `cancelled_before_send`. Once the worker has moved it to Opening, disconnect invalidates it as `remote_outcome_unknown`; late completion cannot overwrite that uncertainty. The state lock orders this transition, and cancellation before Opening prevents transport writes.

Retirement acknowledgement prevents a new connection owner from being admitted while an old attempt still owns sockets. No failed or ambiguous upload is automatically replayed.

## Qualification boundary

Ordinary application controllers return `upload_not_qualified`. Synthetic integration uses a startup-only capability bound to one loopback endpoint and TLS leaf pin, with the expected guest profile. Changing the profile does not broaden that capability. Action arguments cannot enable it.

For a bounded attended qualification, trusted local Rust code can instead call
`SessionHandle::arm_attended_upload` with `LocalAttendedUploadReview`. This input
is neither serializable nor an attached action. The session checks the current
document, revision, unfinished input, build state and complete stored candidate
under its document lock, then arms the controller under the device lock. Arming
does not change artwork or history.

The controller's private one-use permit binds the guest endpoint, TLS pin,
expected identity, profile generation, retained owner, connection epoch, complete
candidate/context/hashes, completion policy and setup-evidence digest. Its
monotonic lifetime is nonzero and at most five minutes. The accepted Begin
consumes it; the worker checks its bindings again, refreshes identity and checks
expiry before opening the file pair. The existing pump checks expiry again at
the first negotiation write after progress callbacks and socket setup. Once a
write is attempted, ordinary transport deadlines and cancellation apply; expiry
cannot imply rollback. Reconnection or replacement cannot inherit authority.

A setup digest binds a reviewed record; it is not a physical readiness check.
The local trial runner must establish that record and attendance before arming.
Neither GUI, attached CLI nor MCP can mint a permit. Public synthetic transport
helpers retain their loopback restriction. This implementation has been tested
with fake TLS peers, and does not establish real firmware acceptance.

Synthetic tests exercise retained ownership, archive reconstruction, deadlines, cancellation, heartbeat service and configuration outcomes. Real submission still requires a reviewed job, fresh device/setup context and attended firmware/placement qualification. Existing neutral offline context and parsed calibration numbers are not proofs of physical alignment, material distance or readiness.

## Private attended diagnostic capture

With the `diagnostics` cargo feature (off by default; qualification tools and
tests enable it), trusted local code can use `arm_reviewed_upload_with_capture`
or `arm_reviewed_frame_captured` to receive an opaque, one-attempt receipt. It
has the same admission checks as ordinary local arming and adds no attached action, socket reader or file I/O inside the pump.
The receipt binds the full candidate, setup digest, epoch and accepted attempt.

The retained owner records control frames before CRC rejection, typed parser
results, transaction/channel identities, range windows and chunk hashes. Bulk
job bytes are not copied into the report. Rejected headers are explicitly
header-only; partial or omitted observations never become complete frames.
Limits are 4,096 records, 512 KiB of raw controls and 2 MiB of encoded report.
Exceeding a limit marks the evidence incomplete rather than changing upload
behavior. The report contains private device data and must stay outside Git.

The worker releases its sockets before publishing the bound final report.
Every owner exit drains a queued capture, including failure during an idle
read. Transport result and authoritative controller outcome remain separate:
a late transport acknowledgement cannot erase disconnect uncertainty. An
unused/revoked permit produces an unbound report; that report cannot qualify an
accepted upload. Enqueue failure reports failure without claiming retirement.

## Shared internal transfer mechanics

`upload.rs` separates a private `TransferMachine` from the public ordinary
`UploadMachine` policy adapter. The core owns payload bytes, hashes, queued
ranges, coverage, request/write budgets, pending tokens and clock/deadline
mechanics. The normal adapter preserves its archive snapshot terminology,
configuration descriptor, outcomes and public API; counters are projected from
the core when snapshots are read.

Internal payload construction accepts a `PreparedTaskArchive` or immutable
`PreparedFrameJob`, never arbitrary raw bytes. A frame payload uses plain
G-code, `tmpFrame.gcode`, and a distinct frame configuration intent. A pure
unit test exercises that typed payload through the same byte-serving methods.
The frame variant remains internal and is not yet connected to transport;
no public normal upload can accept a frame payload. Its next integration must
retain instruction ownership after frame configuration for explicit processing
Stop. The normal adapter continues to retire after ordinary upload completion.

## Operator observations after configuration

The native upload panel can record whether the operator reports pressing the
physical Start button, the observed cutting outcome, and a stationary machine
with the laser off. Each field is independent and initially unset. Record and
correction are local typed Session operations; they issue no device commands.
The existing Configure outcome remains execution-unverified. A reported finished
cut does not establish dimensional accuracy, cut-through or protocol completion.

`upload_operator_observation` is a no-argument, read-only attached CLI/MCP action
returning the latest attempt and its nullable report atomically. The report binds
the original attempt, connection epoch, candidate/source identity and digests,
and stores its own revision and application recording timestamp. Disconnect or
document edits preserve applicability to that historical attempt. A newer attempt
or stale correction revision rejects recording; automation cannot submit reports.
The record is session-local and does not enter project/history persistence or
change upload/review authority. Native interaction qualification is tracked
separately from backend and helper tests.

## Candidate recipe attribution

Both Session preparation paths capture saved material assignments from the exact cloned document and returned compiled processing order. The private immutable candidate stores only assignments matching an emitted vector source ID and its actual active mode. Default/unassigned processing and raster settings are outside this view. Catalogue replacement or removal cannot rewrite a frozen attribution. Candidate summaries, hashes, permit bindings and emitted compiler bytes remain unchanged.

The read-only attached `get_upload_candidate_provenance` action requires `candidate_id`, an integer `offset`, and the usual `expected_document_id`/`expected_revision` source guards. It rejects extra fields and stale source/candidate identity. Each page returns the unchanged candidate summary, `schema_version: 1`, complete `attribution_count`, `attribution_sha256`, `offset`, up to 20 `entries`, and nullable `next_offset`. The digest is SHA-256 of UTF-8 JSON `[1, ordered_complete_assignment_array]`; its version binds that serialization. Offset equal to the count returns an empty terminal page; greater offsets refuse. The serialized page is bounded to 1 MiB, with explicit `provenance_page_too_large` refusal rather than truncation. Legacy synthetic candidates constructed without capture return `provenance_unavailable`; captured production candidates with no saved active-mode recipe attribution return an empty page.

GPUI fetches pages asynchronously through the same getter. Replies and retained pages remain bound to candidate, source, request generation and attribution descriptor/digest. Paging carries no Review/Arm requirement, catalogue/device I/O, physical qualification or remote recording authority.

Recipe navigation stays above a 280 px independently scrolling records area, so a full 20-record page does not bury Next/Previous or expand the outer review indefinitely. Invalidating a prepared candidate also replaces the old preparation-success message with an explicit instruction to prepare and review again.
