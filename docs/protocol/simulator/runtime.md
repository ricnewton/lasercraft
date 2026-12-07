# Running the M1 Ultra workflow model

The active simulator is an independent Rust workspace process, version
`m1-ultra-workflow-1`. It imports no Lasercraft codecs or reducers. The [pinned corpus](README.md)
defines provenance and unknowns; lifecycle timing, LEDs and unsolicited
`/simulator/modelled-status` notifications are modelled, not firmware measurements.

GUI workflows against the simulator are tested in process (`src/ui_tests.rs`);
the few native smoke journeys use the Rust `native-runner`; see the
[runner instructions](../../../verification/NATIVE-RUNNER.md).
Full run output belongs in a fresh child of `target/native-e2e/runs`; CI keeps it
as a workflow artefact. The runner owns the simulator, private
X11 display, HOME, runtime and D-Bus,
and confines the whole stack to a network namespace with only loopback.
X11 evidence does not qualify Wayland or physical cutting.

For a standalone model run, supply a fresh directory on repository SSD:

```sh
cargo run -p lasercraft-simulator -- --cli --loopback --output target/my-simulator --lifetime 600
# In another shell:
cargo run -p lasercraft-simulator -- operator --ready target/my-simulator/ready.json query
```

The process prints `ready.json` metadata and writes a private `guest.json` profile
with exact loopback TLS endpoint, leaf pin and expected M1 Ultra 20 W identity.
`trace.jsonl`, `last-transfer.bin` and `result.json` preserve independent results.
The output directory is 0700; the profile is 0600. The fixture TLS key is
embedded in the test binary and is never written into the output directory. The Python reference and independent test clients retain their
own `websockets` and `cryptography` dependencies; they are not simulator runtime
dependencies.

The operator API is newline-delimited JSON on the published loopback TCP port.
Every reply includes `ok` and either a state or an error. Actions include
`query`, `reset`, `move` (absolute x/y with `units:"mm"`), `distance` (value
with `units:"mm"`), `head` (explicit tuple), `interlock` (closed boolean),
`start`, `pause`, `resume`, `stop`, `advance` (ms) and `fault` (kind).
The [legacy air-assist model](studio-accessories.md) adds `air_assist` with exact
`state` (`on`/`off`), `cut` and `score` (integer 0–4) fields. This controls model
read values only; no vendor setter or physical pump effect is implied.
Fault kinds are `refuse`, `disconnect`, `wrong-id`, `duplicate` and `late`.
Reset closes existing protocol roles and clears transfers. Late replies wait
ten real seconds so the client must abandon them before recovery.

The physical-button model is out of band:

```sh
cargo run -p lasercraft-simulator -- operator --ready target/my-simulator/ready.json start
cargo run -p lasercraft-simulator -- operator --ready target/my-simulator/ready.json advance 10000
```

Start refuses until a valid transferred job is configured and the model
interlock is closed. A protocol `processing/state` Start request is unsupported.
Configuration acknowledgment does not prove execution or completion.

## Real-time playback acceptance

The real-time clock must be tested without operator `advance`. A two-millimetre
linear job at 60 mm/min, sent as an actual ZIP through independent TLS/WebSocket
framing, has one segment and a model duration of 2000 ms. It remains prepared
during a 250 ms wait; 500 ms after operator Start, X must lie strictly between 0.1
and 1.5 mm. Pause must freeze both position and elapsed time across 400 ms. Resume
must reach X2/Y0 and exactly 2000 ms elapsed within 40 polls spaced 100 ms apart.
These retained tolerances detect a stopped clock, early completion or movement
while paused; they are functional model checks, not physical speed accuracy or
a performance benchmark.

With wire recording and Studio events enabled, compact queries must omit the
segment list while the separate preview returns it. Status filtering must
suppress more than five routine updates, omit `MODE_REPORT` from visible log
details, and retain the `WORK_FINISHED` transition. The standalone process,
independent client and test inputs remain separate from application codecs.

## Connection and workflow coverage

Default IPv4 discovery must work without a default route. Its multi-interface
regression uses two private multicast-enabled dummy adapters, each with two
IPv4 addresses, plus loopback. Both unicast discovery ports (25353 and 25454)
and all four multicast endpoints (224.0.0.251:5353, 224.0.0.252:5354,
239.0.1.251:25353 and 239.0.1.252:25354) must reply through each adapter's
reachable address. The encrypted replies' `deviceIp` and `ip`, and the UDP
source address, must agree with that address. Multiple addresses on one adapter
must not prevent startup through duplicate multicast membership.

Starting without address overrides must bind IPv4 wildcard on port 28900.
Guest admission and machine-info requests over actual pinned TLS/WebSockets
must succeed on both adapter addresses and loopback; machine-info's `wlan0-ip`
must match the accepted connection's local address. The request bytes and
identity templates come from the frozen discovery and identity corpora. This
transport regression is separate from Studio GUI connection acceptance.

Lasercraft's simulator capability is injected at application startup through
the `--simulator-profile <path>` command-line option; request arguments cannot grant it. Load,
Configure and Connect still go through the ordinary GUI and shared controllers.
Only an exact endpoint/pin match admits `SimulatedCut` or observed simulated
framing. Physical admission retains its separate local review requirements.
CLI and MCP expose `processing_status` and guarded `processing_command`
Pause/Stop with attempt ID and expected connection epoch. Their reads inspect
the same live observation as GPUI. Command acknowledgment is separate from
observed working/paused/finished/stopped/interrupted/unknown state.

The simulator implements connection/roles, identity/runtime/head/position reads,
heartbeat, independent envelope/CRC decoding, ordered transfer admission,
out-of-order windows, MD5 validation, frame/normal configuration, pause/stop,
operator Start and modelled finish. Rectangle/Circle marking and automatic
Distance now have explicitly modelled adapters; fixed synthetic calibration getters and head reads also exist. Opt-in
V2 direct-IP discovery is available. See [the current route inventory and Studio
barriers](studio-compatibility.md) for exact scope. Accessories, media, firmware
updates and full vendor adapter coverage remain incomplete. Unmodified Studio
compatibility remains an active completion gate. A bounded [ordinary Studio Save/upload/Start/completion journey](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-process-trial-04/README.md) now passes; this does not establish full client compatibility.

The [main firmware lifecycle](studio-firmware.md) supports source-derived Ready, opaque type-2 transfer and upgrade requests. Operator plan, explicit apply/fail and reboot are model policies. Staging cleanup is attempt-bound; committed outcomes survive connection loss. The corrected firmware packet retains 97 passing tests plus an independent 13-test reproduction. Accessory flashing, image validation and durable recovery remain open.

The [adsorption-mat read](studio-mat.md) adds exact operator `{ "action": "adsorption_mat", "present": true }` (or false), a query `adsorption_mat_present` boolean and default absent/off on reset. Vendor setters remain refused. Sanitized startup trace entries use their own versioned diagnostic schema and do not change default notifications or protocol replies.

The [startup homing/calibration read adapter](studio-homing-calibration.md) adds exact `startup_homing`, `laser_serial` and `calibration_point` operator commands with strict atomic validation. The corresponding vendor GET tuples are source-derived; their state/defaults are explicitly modelled. Homing/calibration commands and vendor writes remain refused.

The [machine-lock read](studio-machine-lock.md) adds exact boolean operator `{ "action": "machine_lock", "locked": false }`, snapshot `machine_lock_locked`, and model default/reset true. It is independent of `auto_guards.usb_key`; it changes no automatic-Distance guard or vendor actuation.

[Caller task identity](studio-task-id.md) accepts the exact ordinary Studio config params plus a bounded UUIDv4 taskId after completed upload. Snapshot `task_id`, runtime/config getter and emitted Studio events preserve its spelling. Legacy no-ID behavior stays SIMULATOR-TASK; abort/owner retirement/reset retain existing transfer-scoped identity loss.

The [planar Process accessory adapter](studio-process-accessories.md) exposes an atomic `process_accessories` boolean tuple and exact heighten/gap/drawer/smoking_fan getters. Normal defaults are gap/drawer/fan true, heighten/door false; reset restores them. These read flags remain independent of automatic-Distance guards and lifecycle interlocks.

The [opaque photo-calibration getter](studio-photo-calibration.md) returns model text for the exact M1 activation request. Its strict operator setter and cache replay are tested independently; mobile/cloud image acquisition and device media streaming remain separate unresolved workflows.
