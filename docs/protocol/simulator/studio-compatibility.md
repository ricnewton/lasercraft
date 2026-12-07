# Studio compatibility: current simulator inventory and first prerequisite

13 October 2026. Target remains unmodified Windows Studio 1.9.11 with M1Ultra
extension 1.9.36. This reconciles the implemented simulator with the older WR-01
inventory; it does not mark any whole family complete. The active parallel
completion decision supersedes the older deferred-Studio wording.

The Studio trials and source hashes in this document belong to the pinned
Python reference simulator. They remain historical compatibility evidence, not
verification of the Rust workspace simulator. Re-run the same isolated guest
journeys against a pinned Rust binary before carrying these outcomes forward.

## V2 direct-IP discovery

The first Python implementation was an **opt-in, loopback-only unicast responder**.
This command reproduces that historical setup:

```sh
python3 lab/m1-ultra-simulator.py --output-dir app/target/studio-discovery-run \
  --studio-discovery --port 28900 --lifetime 600
```

The output directory must be fresh. The unchanged defaults select a random WSS
port and disable discovery. `--port 28900` explicitly selects Studio's V2 default;
discovery does not advertise or choose a WSS port. When discovery is enabled
with another WSS port, startup warns that this is a test configuration. Operator access remains on a
separate random loopback port. No non-loopback bind, forwarding, multicast
membership or broadcast is introduced. A host loopback listener cannot be reached from a guest. Root has now proven the
portable simulator process on same-guest Windows loopback with the VM NIC down;
that deployment avoids a bridge. The [actual isolated connection](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-connection-01/README.md) now reaches unmodified Studio's green Ready UI with the synthetic identity. The later [source04 startup comparison](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-connection-02/README.md) reaches normal Ready without those prompts and preserves the interrupted-homing prompt for the abnormal model flag. Subsequent [Process04](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-process-trial-04/README.md) proves the normal upload/Start/completion arm, and [Process06](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-process-trial-06/README.md) proves saved-project Open, Pause, button-gated resume and confirmed Cancel against the simulator. Broader recovery remains unqualified.

The pinned discovery worker's direct-IP path sends UDP on **25353 and 25454**.
Its multicast list uses 5353, 5354, 25353 and **25354**; the different last port
is literal source behavior, not a spelling correction. This slice implements
only direct-IP unicast. Automatic multicast, legacy V1 and UCP/mDNS remain gaps.

The UDP body is 16-byte random IV followed by AES-256-CBC ciphertext with PKCS7
padding. The request key is the shipped UTF-8 `makeblockmakeblockmakeblock-2025`,
zero-padded to 32 bytes. Request JSON is `type=deviceFind`, `method=request`,
with `data.version=1.0`, `clientType=atomnClient`, uint32 `requestId`, and shipped
reply key `makeblocsdbfjssjkkejqbcsdjfbqlla`. The reply uses that key, also
zero-padded, and echoes the request ID under `method=response`. These are public
framing constants from installed source, not a claim of authentication.

Source-derived reply fields are `deviceIp` (with `ip` fallback), version,
deviceCode, deviceId, deviceName, deviceSn and firmwareVersion. The M1 extension
maps `ZH009` to M1Ultra. The simulator's name, serial, ID, IP and firmware string
are explicitly synthetic. It does not impersonate the owner's physical unit.
Optional unmodelled discovery fields are omitted. The original Studio parser
projects this response to `protocolVersion=V2`, `discoverChannel=WIFI`.

Local policies: accept only the pinned request shape/reply key, limit datagrams
to 2048 bytes, refuse duplicate JSON keys/noninteger or out-of-range IDs, silently
discard malformed requests, send only to the requesting 127.0.0.1 peer/port and
use a new IV per reply. CBC provides no authenticity: these checks are parser
bounds, not cryptographic trust. WSS binds before discovery; discovery trace detail is capped at 128 records
with aggregate shutdown counters. Discovery never admits a WebSocket session or
changes processing state. An occupied required port fails startup; it does not
fall back to another network interface or port.

[The frozen corpus](../../../tests/fixtures/protocol/discovery-corpus.json) contains synthetic deterministic
request bytes, expected replies and negative cases. The offline reference
script `lab/m1-ultra-discovery-reference.mjs` pins the original archive and
worker, reproduces every source pin, executes its original encrypt/decrypt,
handshake and parser methods (including deterministic original-encrypt equality), and checks matching,
wrong-ID, wrong-peer, wrong-method and duplicate-peer behavior. Socket globals
throw if accessed. The independently written Python responder/tests do not
import that parser or any production app code. Evidence and byte-range hashes
are in [the verification packet](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-discovery-01/README.md).

## Reconciled implementation coverage

| Family | Actual behavior in simulator | Evidence / remaining completion work |
| --- | --- | --- |
| Discovery/connection | Opt-in UDP V2 direct-IP above; TLS 1.2 WSS `/websocket`, instruction then file_stream, explicit reconnect, Origin check | Source-derived UDP; observed WSS shape. Actual same-guest direct-IP discovery, admission and profile reconnect reach Ready. Multicast and V1/UCP remain unproved; general reconnect/cache recovery remains incomplete. |
| Roles/heartbeat | One instruction owner; generation invalidates retired file role; instruction reserved-ID ping, exact `02`/`82` file heartbeat | Observed/source-derived plus local ownership policy. Actual Studio startup and 36 successful ping replies are recorded in the connection packet; broader ownership/recovery variants remain incomplete. |
| Identity/status/events | Pinned fresh-guest parity construction including Intl timezone/fallback; source-consumed machineInfo with synthetic identity; full observed runtime-infos shape; default model diagnostics or opt-in Studio REPORT/NOTIFY adapter | Identity and event replies reach scoped original consumers. Idle/head envelope metadata observed; WORK_* lifecycle outer projection and timing modelled. Actual source04 normal startup reaches Ready without calibration/homing prompts; interrupted flags retain the homing prompt. Other refused getters and lifecycle/event coverage remain partial. |
| Transfer | Negotiated file upload, two out-of-order windows, 1024-byte packet ceiling, MD5, abort; UTF-8 frame or two-member job archive; config after complete with exact caller taskId or legacy label | Source-derived framing, model windows/timing. Other archive resources, retransmission/progress/resume, file-only failure recovery remain unqualified. |
| Lifecycle | Configured → prepared → operator Start → started → virtual-clock finish; Pause/Stop, resume, interlock stop, faults | State vocabulary/source consumer including late-finish cancellation checked; timing and WORK_* outer envelope modelled. No vendor Start invented. [Actual Studio Process04](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-process-trial-04/README.md) saves a native project, uploads its own archive, waits for the model button, and displays Working then Complete. [Actual Studio Process06](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-process-trial-06/README.md) additionally opens the saved project, pauses, waits for an operator resume after Continue, and confirms Cancel to Task canceled on the same uploaded task. Both arms used immutable simulator44408017. Exact pause/stop params are source-derived (trace action is null); accepted routes/status and UI transitions are observed. Broader recovery remains pending. |
| Buttons/LEDs | Operator Start, point, pause/resume/stop; model LED projection | Modelled; actual device encodings and refusal semantics unknown. |
| Position/marking | X/Y read and out-of-band movement; observed-shaped head NOTIFY; model rectangle/circle adapters; exact [vendor marking enter/exit and point delivery](studio-vendor-marking.md) used by all four Studio shapes | Source-derived point consumer; outer MODE_CHANGE envelope and coordinates/timing modelled. [Implementation proof](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-vendor-marking-implementation-01/README.md) passes120 checks plus independent12-process reproduction, including startup ordering, stale attempts and reset admission. [Actual unmodified Studio marking trial01](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-marking-trial-01/actual-README.md) completed Rectangle and Circle guide/captures/End/Done with visible overlays and cleared reservations. [Continuation02](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-marking-trial-02/actual-README.md) subsequently completed Polygon and Line guide/points/End/Done. Cancel reached its unfinished-marking confirmation but the exact Yes button was not admitted by the frozen driver; no confirmation click occurred. Both trials shut down cleanly. New Mark replaces the prior local region set. Six nonzero background startup replies remain recorded. Coordinates/button capture are operator-modelled; physical capture and completed Cancel compatibility remain unqualified. |
| Distance | Operator material Distance; unchanged `/simulator/automatic-distance/v1`; bounded [vendor planar adapter](studio-vendor-distance.md) for attitude, touch, probe, absolute return and relative recovery | Source-derived tuples/consumer decisions; model ownership, deadlines, motion acknowledgement and datum. Actual simulator replies pass13 original-consumer cases. Real Studio automatic-Distance UI, physical units/accuracy and other-tool behavior remain unqualified. |
| Tools/accessories | Head tuple read/operator change; exact legacy air-assist config/state reads, two strict legacy gear setters and operator tuple; exact taskId getter matches runtime; exact adsorption_mat and machine-lock reads; planar gap/drawer/heighten/fan getter tuple and atomic operator | [Read slice](studio-accessories.md) uses observed-derived on/4/1 fixture and original consumers. [Mat presence](studio-mat.md) is explicitly modelled with a source-derived getter. [Planar guard reads](studio-process-accessories.md) pass original source checks with model values. [Legacy gear writes](studio-air-assist-writes.md) pass 108 regression checks and six independent process checks, with model admission/persistence and original callback replay. Native Studio Settings, physical pump, lock/tool lifecycle, V2 actuation, purifier/other accessory state and other vendor setters remain unqualified. |
| Calibration | Exact source-consumed Zcontrol1–4 and drivingLaser1–2 point getters, laser serial getter and operator model values | [Startup read adapter](studio-homing-calibration.md) independently exercises coordinate/serial consumers and refusal-to-prompt logic. Model points and serial do not prove physical alignment, nonlaser SN comparison or complete calibration. |
| Camera/media | Exact opaque [photo-calibration getter](studio-photo-calibration.md), strict operator model and original cache replay; no device image/stream service | [M1 applicability evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-camera-applicability-01/README.md) establishes mobile/cloud photo-background flow and external image-loader dependencies. Generic media role activation, payloads, geometric correction and whole background workflow remain unproved; absence of an implementation is not proof of absent hardware. |
| Firmware | [Main-image lifecycle](studio-firmware.md): exact Ready/type-2 transfer/upgrade requests, verified opaque staging, detached commit, explicit model apply/fail/reboot and coherent installed version | Corrected attempt-bound cleanup passes 97 checks plus independent firmware reproduction. Actual Studio update UI, image validation, accessory flashing, flash progress, rollback and durable recovery remain unqualified. |

## Guest admission and identity

[The identity corpus](../../../tests/fixtures/protocol/identity-corpus.json) freezes requests made by the pinned
original `ParityService.execute`, the exact M1 V2 machineInfo request, a synthetic
reply, original consumer projections, and admission refusal cases. Six timezone
cases include regional identifiers, a signed `Etc/GMT+1` name and the original
empty-string fallback when Intl throws. Admission requires the shipped guest
user/key and empty token. A maximum 128-character opaque timezone syntax is a
local parser policy, not evidence of a firmware timezone registry. The existing
Lasercraft profile still emits UTC; logged-in/cached-token sessions are unsupported.

The identity reply now supplies every field consumed by the scoped V2 connection
and M1 extension transforms: device code/name/ID/serial, IP interfaces, subtype,
MAC/UUID, laser profile and nested firmware version/modules/accessories. `ZH009`
and the field paths are source-derived. Name/ID/serial are visibly synthetic and
match discovery. Empty interface and accessory versions make no hardware-presence
claim. Nominal 20W/ACTIVE_LASER follows the shipped head-3 mapping; current operator
head changes remain a separate model. This is a source-consumed identity snapshot,
not a complete vendor startup or general firmware schema implementation.

The independent reference probe executes both original consumers using the actual
simulator reply and checks wrong device code, missing/mismatched serial and the
old insufficient firmware shape. Network/cache boundaries and a narrow subset of
JSON/string helpers are substituted; no full extension or Studio runtime executes.
[The verification receipt](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-identity-01/README.md)
records those boundaries, per-field provenance and 44 passing Linux checks.

## Concrete remaining Studio barriers

1. **Startup feature completion:** [actual same-guest Studio](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-connection-01/README.md)
   reaches green Ready after real direct-IP entry and profile reconnect. Calibration
   and interrupted-homing prompts in that older source03 run led to the reset/homing
   [read adapter](studio-homing-calibration.md). The actual source04 comparison now
   shows normal Ready without those prompts, interrupted Ready with its warning,
   and active Ready without an immediate prompt. No homing or processing was executed.
2. **Admission variants:** fresh guest construction and identity projections now
   pass offline. Logged-in users, cached/cloud tokens and pairing remain unsupported.
   A named capture/source case is required before implementing those variants.
3. **TLS:** the portable Windows driver proved the known fixture leaf and TLS
   upgrade. The actual Studio trial now connects through this exact TLS fixture. This does not establish a general certificate policy for other peers or profiles.
   Do not add blanket acceptance to Lasercraft or copy a physical certificate.
4. **Events/startup:** [the opt-in adapter](studio-events.md) now pins observed
   idle/head REPORT/NOTIFY metadata and executes original socket, renderer callback
   and M1 state consumers. Lifecycle WORK_* outer envelopes and timing are modelled;
   actual Studio now displays Ready from startup state, with source04 startup prompts matching the tested model scenarios. Process04 and Process06 prove the completion and Pause/resume/Cancel rendering above; they do not isolate listener timing from runtime-infos initialization or establish broader recovery.
   The exact legacy air-assist, task-label, adsorption-mat and [machine-lock](studio-machine-lock.md) reads now pass scoped original consumers; the opaque `/v1/parts/control` POST and other startup reads remain refused.
   No generic startup success is added.
5. **Feature transports:** modelled marking/Distance URIs remain reserved for
   Lasercraft. Keep them stable while separately implementing evidenced vendor
   adapters. The Process04 normal arm now exercises original Studio transfer and completion;
   Process06 additionally proves Pause/button resume/confirmed Cancel. Broader recovery and feature transports require their own real Studio journeys.
   Local identity/accessory fixtures do not prove full boot/setup or physical outcomes.

The event packet uses a bounded redacted extraction of existing OBS-002/003
captures supplied by the VM-owning worker; it performs no new device exchange or
Studio run. The subsequent actual connection packet records fresh-profile startup and the
refused startup tuples; precise refusal-to-prompt mapping and lifecycle listener
timing remain to be qualified.
Use `--studio-events` explicitly alongside `--studio-discovery --port 28900` for
that isolated trial; the default remains Lasercraft model diagnostics.

The [prepared connection trial](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-trial-preparation-02/README.md) reuses the proven private Windows profile boundary. A separate [mat/trace packet](studio-mat.md) now records sanitized startup tuples; deploy a new immutable source version for those fields. Original connectInfo failure tolerance and the activation mat gate are pinned separately; neither proves actual Studio boot.

Actual trial03-01/02 evidence is frozen in [Studio connection01](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-connection-01/README.md). Its Ready milestone advances this inventory without completing the twelve families.

The machine-lock adapter is an offline read slice after source04 startup, with explicit model on/off state. The later [planar guard adapter](studio-process-accessories.md) supplies heighten/gap/drawer/smoking_fan reads from explicit model flags. ext_purifier and statistics/config aggregates remain refused; the later [opaque photo-calibration getter](studio-photo-calibration.md) is implemented. [Caller taskId-bearing upload configuration](studio-task-id.md) now has an offline adapter and original-consumer checks. It preserves existing transfer-scoped identity loss on owner retirement; actual ordinary Studio Process is now proved by Process04/06 above; durable recovery remains unproved.
