# M1 firmware lifecycle: source contract and independent model

## Full-size image extension — 21 October 2026

The Rust simulator now permits main firmware plans and type-2 transfers up to
268,435,456 bytes (256 MiB), covering the acquired official packages. This is a
resource policy, not a measured device capacity. Ordinary jobs and individual
packets retain their previous 1 MiB bounds. Images above 1 MiB use reverse-order
windows of at most 512 KiB; this avoids truncating the three-byte window length.
Small fixtures retain their original two-window behavior.

Firmware bytes remain opaque and are never executed. Completed bytes are retained
in last-transfer.bin; the model keeps digests, length and attempt metadata without
an additional base64 copy in internal transfer state. Public snapshots already
omitted that internal field. Apply/fail remains an explicit operator outcome;
receiving a real ZIP does not prove its validity, flashability or physical results.

Real-process tests in simulator/tests/firmware_images.rs cover large synthetic
apply/fail and an explicit local-archive test covers the acquired 69 MB package.
The previous 13 firmware lifecycle cases pass with the updated size policy.

## Settled independent model policy

The reviewed model accepts exact operator `firmware_plan` fields `content_id`,
`size`, `sha256`, `target_version`: main ID `xTool-m1-ultra-firmware`, integer
size 1..268435456 (not bool; extended 21 October), lowercase 64-hex SHA256, ASCII version length 1..64,
full-match `[0-9]{1,6}(?:\.[0-9]{1,6}){2}(?:\.(?:[A-Za-z]{1,8})?[0-9]{1,6}){0,5}`.
This is model admission, not vendor validation/antirollback. Spelling is retained.

Plan arming requires IDLE with no job transfer, marking, Distance or active
firmware reservation. It invalidates previous terminal reboot authority. Ready
consumes the plan into an immutable generation-bound attempt with a monotonic
process-lifetime integer token, allocated outside reset state. Phases are ready,
staging, staged, upgrading, applied, failed. Plan/ready/staging/staged/upgrading
exclude job upload/config/Start, marking and both Distance adapters even while
projecting IDLE. Identity/status reads remain available. Type2 opaque data bypasses
job ZIP/UTF8 interpretation but cannot be configured as a job.

Precommit abort, transfer failure or either owner-role loss invalidates staging
and releases the reservation; a fresh plan and Ready are required. Complete bytes
must match both wire MD5 and plan SHA256/size before staged. Commit requires staged
data and the same instruction owner, then detaches the attempt from connection
ownership. Connection loss cannot erase or implicitly settle this committed
attempt. Status projects P_UPGRADE, without job identity, until explicit outcome.

File-handler cleanup carries the attempt token captured before its awaited work.
It can retire only that token's staging. Aborting A and arming B on the same
instruction generation does not let A's later close, timeout or stale chunk
invalidate B. Instruction-owner retirement still retires all current staging
owned by that generation. File callbacks also check transfer object identity and
attempt token before publishing completed bytes.

`firmware_outcome` requires exact `{action,token,result}`; result is `apply` or
`fail`, accepted once while upgrading. Apply installs target spelling; fail keeps
the old version; both return status to IDLE with distinct operator outcome and
retained attempt/digest evidence. `firmware_reboot` requires exact `{action,token}`,
accepted once after terminal outcome; it retires current owners and pending work,
preserving installed version. No reboot while upgrading. Reset clears all firmware
state/restores baseline but never reuses tokens. New plan invalidates old reboot
authority. No automatic flash deadline, hidden return or wall-clock settlement.
Reboot also requires no competing job transfer, marking or Distance and IDLE;
an old terminal attempt cannot silently cancel unrelated newer work.

Installed version is coherent in machineInfo and discovery. The startup guest
profile remains pinned to its original expected identity; clients must explicitly
accept changed identity rather than having their expectation silently rewritten.
Snapshot `version` identifies simulator protocol; `installed_firmware` identifies
the mutable synthetic firmware. No vendor flash-progress/result envelope is added.

The failure proof uses a strictly newer synthetic target and requires recorded
outcome plus matched staged digest. Version comparison alone can pass after a
failed update if the old version already meets the target. Detached outcome,
tokens and reboot are reviewed model policies, not physical firmware claims.

13 October 2026. This describes the bounded independent firmware model and its
pinned client contracts. It does not establish full Studio update acceptance.
No VM, external network, firmware download, image execution, hardware operation
or production-code import is part of this implementation.

## Applicability and executable evidence

A separate reference check executes 51 assertions. `firmware-corpus.json` records all 37 source pins, cases
and synthetic collaborators. The archive/member hashes match the existing
identity and Distance evidence. The evidence README contains the exact command.

M1 explicitly constructs `yD`, which extends exported shared `Firmware` (`yP`),
sets `useMultiPackages=true`, delegates upload to `uploadAllFirmware`, delegates
version checking to `checkAllFirmwareVersion`, and overrides final verification
to ten attempts at two-second intervals. Its main content ID is
`xTool-m1-ultra-firmware`. M1 maps V2 to descriptor factory `N_`; the factory itself
is pinned, including the following requests. These are M1 V2 contracts, not
borrowed `/v1/platform/device/upgrade/*` APIs or the legacy HTTP `/package` API.

The download decorator names connect/online/idle guards. That decorator body and
the cloud/UI eligibility journey were not executed. Original scoped download
code receives supplied metadata; its download seam returns a local, harmless
Blob. This does not prove the full offline Studio firmware dialog is usable.

## Exact ingress and client projections

| Stage | Original M1 V2 contract | What it establishes |
| --- | --- | --- |
| Ready | `PUT /v1/device/upgrade-mode`, params `{mode:"ready"}`, data `{force_upgrade:"1",machine_type:"MLM"}`, timeout 60000 | Successful transport is unconditionally projected to `{result:"ok"}`. Raw payload is not validated as a flash result. |
| Image | File descriptor `isFileTransfer:true`, `type:"POST"`, params `{action:"burn",fileType:2,fileName:"package.img"}` | Original generic file builder selects file type 2 and name `package.img`; it does not send `action` in the upload negotiation. |
| Negotiation | `PUT /v1/filetransfer/upload`, data `{filetype:2,filename:"package.img",filesize,digesttype:1,digestdata,channel,packetsize}` | Original uploader calculates MD5 over opaque bytes. Packet size becomes the minimum of offered and returned sizes. No ZIP/member/image interpretation is established. |
| Begin upgrade | `PUT /v1/device/upgrade-mode`, params `{mode:"upgrade"}`, data `{force_upgrade:1,action:"burn",atomm:1}`, timeout 120000 | Successful transport is unconditionally projected to `{success:true}`. Note the numeric force value, unlike Ready's string. |
| Poll | `GET /v1/device/runtime-infos`; projection `reply.curMode.mode` | Shared caller continues for `P_UPGRADE`; **any other string** ends polling, including a synthetic error-mode string. Transport errors are returned to the predicate and do not themselves end it. |
| Final version | M1 `getDeviceInfo` projection from `/v1/device/machineInfo`, then main/accessory content map comparison | Raw `firmware.package_version` or fallback `master_h3_laserservice` feeds the main content version. `firmware.version` supplies children; those children do not replace the main target version. |

The probe uses the original instruction merge/transport projection and file
builder/negotiation methods. Binary socket framing and actual file streams are
not run in this packet. The synthetic Blob says `SIMULATOR ONLY: not firmware`;
no vendor firmware bytes are embedded or obtained.

## Consequential caller behavior

* Ready refusal prevents transfer; a Ready exception propagates. After a
  successful Ready result, upload exceptions and the 120000 ms no-progress
  rejection are caught, and the caller still sends the upgrade notification.
  The timeout case uses a genuinely pending upload promise, and checks that the
  original catch branch ran. The watchdog's schedule/reset/cancel/rejection are
  independently executed with inert timers.
* Upload progress is `(alreadyLoaded + loaded)/selectedPackageBytes`. It resets
  the upload watchdog. This is transfer progress, not flash progress. No vendor
  flash percentage or firmware REPORT/NOTIFY envelope was established.
* A false notification result prevents polling; a notification exception is
  caught and polling still follows after the default 4000 ms delay. Successful
  transport hides raw reply content through the descriptor transformation.
* Status polling specifies 3000 ms intervals and maximum 200 tries. Its elapsed
  check is strictly `>300000`, not `>=`. These are client clock rules; the probe
  drives the original callback/predicate using a synthetic clock and poll
  scheduler. It does not assert firmware timing or execute the complete poll
  scheduler implementation.
* M1's two protocol configurations cause the shared new-protocol reconnect path
  to apply even when the current protocol is V1. Already-connected owners skip
  reconnection. For a disconnected owner, the original caller can use discovered
  protocol/target values, or reconnect using prior target, method, device code,
  protocol and serial. This is reconnect support, not evidence of a reboot
  command or a mandatory reboot interval.
* Final version comparison normalizes digit groups to the first three plus the
  last group. `40.41.018.2020.01.ht4` becomes `40.41.18.4`. Equal or higher passes;
  lower, empty or missing main content fails. M1 tries ten times, delaying 2000 ms
  between unsuccessful attempts. The final attempt can return a map containing
  `false`. An empty target map returns `{}` immediately; a model must not mistake
  that vacuous consumer result for an applied image.
* `uploadAllFirmware` dispatches the main content ID separately from accessories,
  waits 10000 ms after packages by default, and can return `true` despite a
  recorded accessory failure. Its shared `isFirmwareUpgrading` flag is cleared
  in `finally`, including a main-upload rejection. These are client results,
  not device commit receipts.

## Required runtime proof

Run original M1 upload/version consumers against real-process replies with a
small synthetic file and pinned expected byte digest. Show Ready → transfer →
upgrade status → explicit apply → reboot/reconnect → new `machineInfo` version →
original comparison true, and old/failed version false. Preserve the original
client's permissive catch behavior in negative cases; it must not trick the
simulator into committing an incomplete transfer.

Cover exact methods/keys/types, string versus numeric `force_upgrade`, admission,
no plan, active-job/Distance conflicts, wrong owner/channel/name/type/length,
partial/bad-digest bytes, repeated Ready/upgrade, abort, disconnect before and
after accepted upgrade, stale operator attempt token, failure, reset, reconnect,
second firmware attempt, and full-snapshot nonmutation for every refusal.
Verify normal job transfers and the previous simulator suites remain unchanged.
No runtime firmware result code or raw `success` field is claimed from this
source; reuse only the independently established generic transport envelope and
label new device-side decision codes as model policy.

## Named unknowns and full scope

**Unknown package validation:** inner image structure/signatures, device limits,
firmware compatibility/antirollback and actual device rejection details.
**Unknown flash lifecycle:** hardware progress envelopes, reboot trigger/duration,
rollback, power-loss durability, restart recovery and post-update module versions.
**Unknown Studio whole journey:** fresh-profile cloud metadata availability and
the original offline UI's path to selecting a package. The scoped caller proof
does not establish that UI or authorize downloads. Accessory flashing has a
separate shared task path and remains outside this main-image packet.

All twelve families remain in scope. This main-image model is a partial firmware
lifecycle slice, not completion of the firmware family.
Discovery/roles/status/transfer/job/buttons/position/Distance/tools/calibration
still have their recorded completion boundaries. The vendor Distance source and
runtime packet has advanced beyond the earlier audit's absent-adapter row;
its separate final review/integration receipt is authoritative. Accessory flashing, image validation, rollback and durable firmware recovery
remain unimplemented. Camera/media also remains
unimplemented; M1 applicability must be established before inventing a camera.

`lab/test-m1-ultra-firmware.py` exercises independent real TLS/WebSocket/file and
operator clients. `lab/m1-ultra-firmware-consumer.mjs` replays the captured replies
through pinned original caller and version functions. See
[`simulator-firmware-implementation-02`](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/simulator-firmware-implementation-02) for the corrected revision,
checks, actual reply artifacts and limitations. The original 51-case corpus is
unchanged: its instruction case retained a third Ready from the later deliberately
failed-transport test through a shared array reference. Successful two-stage
replay selects its first two entries; the third is not a third update stage.
