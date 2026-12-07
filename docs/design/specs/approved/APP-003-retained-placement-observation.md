# GUI cutting: first retained-placement contract proposal

11 October 2026. **Tranche A approved by root after Astra review; adjacent native and arm slices remain proposals.** First tranche: retain/adopt the full placement observation already read by the owner, with strict fake-peer tests. Adjacent native consumer: configure → explicit read → actual Distance/accessory review → placed Prepare. Local arm/upload follows its own narrow guard freeze. This follows the current frontier.

## Exact existing boundaries

- [transport::read_placement](../../../../src/transport.rs:1197) performs identity → installed head → absolute position → laser point1 → point2 on the retained instruction socket. It preflights five **dynamic** next_wire_id values; existing operation deadline/unsolicited limits/correlation apply. Failure retires the owner. `PlacementSuccess` owns non-Clone `PlacementEvidence`, with explicit getters; sequential observations are not a simultaneous physical snapshot.
- [Current owner worker](../../../../src/device.rs:2113) already runs this entire bundle for `PendingOperation::FramePosition`, then keeps only the absolute-position reply. Publication checks flight/generation/owner-token/epoch/state/retirement. Valid frame position requires both XY within0–300; its monotonic deadline starts at read admission.
- [Saved verifier](../../../../src/placement_evidence.rs:176) insists on schema1 admissionID2/refreshedID3/reads4–7. **Do not serialize live reads into this schema, rewrite IDs, or treat caller JSON/hash as live origin.** Keep that saved-record verifier independent.
- [Local adoption](../../../../src/session.rs:650) takes Session mutex then device lease, matches guest endpoint/pin/exact identity, validates before publishing, and invalidates an old placement-bound candidate only after successful replacement. [Owner binding](../../../../src/device.rs:452) is private generation+owner-token+epoch. Existing saved-record adoption binds current owner but does not claim an older record came from it.
- [Setup lifetime](../../../../src/placement_setup.rs:106): original observation start max5minutes; actual Distance observation max15minutes; wall+monotonic checks; finite Distance>0 and≤33mm within the two-point Z interval, no extrapolation. Confirmation/Prepare cannot renew either timestamp.
- [Placed Prepare](../../../../src/session.rs:717) derives context from retained setup, compiles outside both locks, then rechecks source/setup/owner/time. Immutable candidate holds compiler bytes and setup. `try_placement_candidate_review` uses nonblocking Session→device locks; None is busy, not permission to proceed.

## Tranche A: private full record and local ID adoption

Retain one `RetainedPlacementRecord` beside device owner state, moving the actual `PlacementSuccess` into it. Capture immutable profile association and flight binding, original accepted wall/monotonic start, completion wall/monotonic time and original monotonic expiry. Publish it alongside the existing valid frame-position record only after the current successful flight checks. **Preserve current invalid/missing/out-of-range XY failure/retirement behavior**; splitting position eligibility from calibration is a separate change.

Associate an opaque observation ID with that same position observation. Separately hash a version-tagged, ordered encoding of the five actual successful **parsed replies**, preserving dynamic IDs and unknown fields. Digest is not a raw-wire hash or saved-JSON authentication. Only the successful retained worker constructs this record. Default Debug/public summaries omit raw replies, endpoint, pin and credentials.

Expose a bounded read-only `PlacementObservationSummary`: ID/digest, original times/epoch, projected identity/head/points/optional-axis position, fresh/current-binding flags and physical-unqualified classification. It cannot be turned back into a live record. Proposed local shared seams:

```rust
SessionHandle::try_placement_observation_review()
    -> Option<Result<PlacementObservationSummary, ActionError>>;
SessionHandle::adopt_current_placement_observation(
    observation_id: &str,
    expected_connection_epoch: u64,
    reviewed_head: ReviewedInstalledHead,
    distance: &LocalDistanceObservation,
) -> Result<PlacementSetupSummary, ActionError>;
```

Existing attached `refresh_frame_position` remains the explicit read initiation; no new request descriptor/network sequence is needed. No attached adoption/arm action or arbitrary record/association/owner-token argument is added. The summary is inspection, not authority.

Live adoption accepts an opaque non-Clone, nonserializable `LocalDistanceObservation`, whose private original wall/monotonic anchors and fixed15minute deadline are minted only by an explicit local measured-now action, with no caller-supplied timestamp parameter. Polling, editing, Apply, Prepare and confirmation never mint or refresh it. Same capsule remains subject to its original deadline across new placement reads and re-adoption; a changed value requires a new explicit actual measurement action. Legacy saved-record `LocalDistanceReview` stays unchanged.

Local adoption locks **Session→device**, obtains a lease verifying current successful record ID, exact guest/profile/owner association, no pending/retiring owner and original freshness, then projects the internally retained record. Add a **crate-private** constructor in placement_evidence borrowing `PlacementSuccess.evidence` and internally supplied association/times. Reuse existing identity/head/calibration/position projections; transport already established actual response correlation. Require exact configured firmware for this adoption path, matching the saved verifier's stronger expectation; ordinary guest Connect keeps optional-firmware compatibility.

Require four complete captured head integers equal to the explicit local reviewed expectation. The owned-device observed tuple is **driving3/drived41/drivingLock1/drivingError0**, placement read research line91. It is a narrow reviewed tuple, not generic head autodetection or proof from laserPower20 alone; lock1 must not be inverted into unlocked0. Missing/mismatching head, incomplete/nonfinite/equal-Z calibration, stale/future times, wrong ID/epoch/association or invalid Distance refuses without replacing a valid setup. UI uses an explicit expected tuple and actual fitted-head review; generic head policy remains separate.

Reuse `AdoptedPlacementSetup::new` for current numeric/time/offset validation. A live-origin setup additionally retains the immutable record binding and original monotonic deadline, so delayed/repeated adoption or wall rollback cannot extend eligibility. Distance expiry must be capped by the original immutable manual-observation capsule deadline, not recomputed from adoption-time wall clock or a newly refreshed placement record. Use checked arithmetic and retain future-time refusal. Re-adopting the same original Distance timestamp after wall-clock rollback must never extend its original monotonic deadline; test near the15minute Distance limit while placement is still fresh, including a new placement record reused with the same capsule after rollback. New setup summary identifies retained-owner provenance as physically unqualified; saved structural classification remains distinct. No document/history/selection/revision change.

Refresh admission clears the full record alongside current position, immediately making old **live-origin** setup/candidate ineligible. Obsolete completion cannot revive it. Extend current owner/setup validation and live-bound arm/Begin checks to require the same current record membership as well as existing owner/time checks. Legacy saved-record setup semantics stay unchanged. Successful re-adoption/revoke uses current placement candidate invalidation; failed adoption preserves prior state.

Transport/projection/digest runs without Session lock. Worker publishes under device lock only and never calls Session while holding it. Compilation preserves reservation→unlock→compile→relock/recheck. Nonblocking review remains busy when either lock is unavailable. GUI adoption/Prepare runs on a worker, not its event thread.

Bounded likely paths: device_identity.rs, placement_evidence.rs, placement_setup.rs, session.rs and focused tests. No document format, settings framework, dependency, transport descriptors or production changes until approval.

## Adjacent native consumer and later upload gate

Native setup uses existing strict `GuestProfileSetup` and guarded `configure_guest_device`: supplied literal endpoint/port/pin/timezone/exact M1Ultra20W firmware, no network on Configure, no discovery/trust acquisition/fallback. Separate Connect and explicit current-owner identity/runtime/placement reads; display timestamps/raw mode/unknown/error rather than generic Ready. No periodic network polling/retry. Configuration/reconnection requires existing Disconnect completion and clears stale local review.

Enter actual measured Distance and its **actual original observation time**, with separate unchanged-setup acknowledgement. Typing/Apply/Prepare/confirmation never substitutes current time. Display original time and15minute limit. Adopt the current displayed observation ID/epoch through Tranche A, then shared `prepare_upload_with_placement` for guarded document/setup, explicit material and accessory profile.

Accessory review admits only existing `PlanarAccessories` tuples(75,500,3,2,50) or(100,500,3,4,50), Air Assist Off or Cut/Score0–4. Values are explicitly manually reviewed; workhead reads are **not accessory configuration**, and no firmware/catalogue default is invented. Retain actual review time/unchanged assertion for the subsequent arm contract. Neutral offline remains visibly separate. Review must expose original placement/Distance times, interpolated XY/signed offset, profile, all setup/approach/cutting/return XY/Z travel and full immutable candidate/document/revision/archive+G-code hashes/lengths; both qualification flags remain false. Changed draft/source/owner/setup refuses stale completion and clears local exact-candidate review. This consumer reaches placed Prepare/Path/local review and **does not arm or upload**.

Later minimal complete journey: current local physical setup/attendance/travel review → exact shared candidate arm → one `CompletionPolicy::Configure` upload → physical Start once only after unambiguous Configured result. Existing nonserializable `LocalAttendedUploadReview` and one-use permit remain the boundary; no MCP/CLI arm. Attached callers may consume an already locally issued exact permit. No Start opcode, automatic retry, completion inference or timestamp renewal.

Two explicit subsequent gaps require root/Astra freeze, not a broad redesign:

- **G-ARM-01 runtime:** current `RuntimeObservation` stores wall time/identity/raw mode but no private owner/epoch expiry token. Connected publication validates its flight, yet current arm/Begin do not independently require fresh P_IDLE. Minimal later change retains successful current-owner runtime binding/time and validates it under the existing device lock at local arm/permit admission. Exact age policy and newer failed/non-P_IDLE behavior need approval; cached JSON or UI-only checks are insufficient.
- **G-ARM-02 accessories:** choose bounded typed actual manual review with original observation time/unchanged assertion matched to candidate profile, or an additional retained accessory reader. Transport already has `read_accessory_settings`; device/session currently do not expose it. Neither choice may claim autodetection or permit stale manual review. This gap does not block placed Prepare.

Physical cover/key/baseplate-riser/extraction/stop access remain explicit operator review, with unsupported firmware facts unknown (admission research). Configuration ACK is not execution. Measurement, registration, cut-through and Stop-during-motion remain separately attended ST-018; the [historical square](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/framing-attended/physical-square-2026-10-10.md) grants no new attendance.

## Focused acceptance before merge

1. Fake peer performs earlier identity/runtime reads, then placement with dynamic IDs: actual constructor accepts correlated values without ID rewriting; saved verifier remains fixed-ID. Full parsed-bundle digest covers every reply/unknown field; snapshots/Debug remain private.
2. Configure sends nothing; explicit read sends only existing five requests in order on one owner. Partial/error/timeout/late/wrong-owner/send-failure paths publish no adoptable record and preserve existing frame-position retirement/tests.
3. Correct current ID/epoch/reviewed tuple/actual Distance succeeds; wrong head/ID/association/firmware, invalid points/Distance or stale/future timestamps refuse atomically. Fabricated summaries/JSON cannot supply live provenance. Document/history/selection/candidate behavior matches current successful versus failed adoption semantics.
4. Inject wall+monotonic clocks: original5minute placement/15minute Distance limits, delayed adoption, confirmations and rollback never renew. Refresh/reconnect/profile/owner replacement invalidate old live setups; saved-record behavior remains separate.
5. Busy review is None; forced refresh/adoption/disconnect/compile races finish without lock inversion. Shared placed Prepare rechecks source/setup/owner after compile and never publishes old completion/alternate bytes.
6. After A, isolated native fake-peer config/read/actual-time/profile/adopt/placedPrepare agrees with real attached session/revision/candidate inspection. Unsupported/stale states remain pending/refused. No arm/upload/device motion in this first consumer.
7. Only after G-ARM-01/02 freeze: fake peers prove missing/stale/superseded runtime/review/permit refuses before upload bytes; attached callers cannot arm; one-use exact consumption, configured versus uncertain/cancel outcomes and no Start opcode. Physical acceptance remains later attended work.

**Readiness:** Tranche A approved11October2026 with the original Distance monotonic-expiry clarification above; native placedPrepare consumer next; arm/upload admission policy and physical qualification still open. Assertions above are proposed fixtures, not observed tests. This packet used source reads only; no build, network, device or VM action.
