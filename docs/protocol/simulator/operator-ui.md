# Native simulator operator UI and passive position

The independent Rust simulator is the `lasercraft-simulator` workspace crate.
Its default entry point opens a native GPUI operator window. The window, headless
operator CLI and out-of-band operator socket observe the same simulator model;
Lasercraft and Studio connect through the separate vendor protocol. The crate
does not import Lasercraft codecs, reducers or expected-output generators.

## Launch and control

From the repository root:

```sh
cargo run -p lasercraft-simulator
# Bind the device simulation to loopback for a manual local session:
cargo run -p lasercraft-simulator -- --loopback
# Headless, isolated process test with an ephemeral device port:
cargo run -p lasercraft-simulator -- --cli --loopback --port 0 --no-discovery
```

The simulator writes `ready.json` and `guest.json` in a fresh output directory
and prints the readiness record at startup. Use `--output TARGET` to choose that
directory. A manual run has no time limit; tests pass `--lifetime SECONDS` so a
leaked simulator stops itself. The operator socket listens on 127.0.0.1 even when
the device simulation has a LAN address. Closing the native window, Ctrl+C or
lifetime expiry stops the process.

The same binary sends operator commands to a running instance:

```sh
cargo run -p lasercraft-simulator -- operator --ready target/simulator/INSTANCE/ready.json query
cargo run -p lasercraft-simulator -- operator --ready target/simulator/INSTANCE/ready.json move --x 100 --y 80
cargo run -p lasercraft-simulator -- operator --ready target/simulator/INSTANCE/ready.json distance 10
cargo run -p lasercraft-simulator -- operator --ready target/simulator/INSTANCE/ready.json start
cargo run -p lasercraft-simulator -- operator --ready target/simulator/INSTANCE/ready.json advance 10000
```

The operator CLI also has `pause`, `resume`, `stop`, `reset`, `shutdown` and
`request JSON` for bounded advanced actions. The GPUI window offers head drag,
numeric XY and focused arrow-key movement (1 mm, Shift 10 mm), material
Distance, physical Start/Pause/Resume/Stop, clock advance and a communications
log. It displays confirmed model state; refused moves do not move the marker.
Movement is refused while automatic Distance owns the carriage. Start requires
an appropriately prepared job. Controls do not simulate physical laser output.

The initial head position is X=10, Y=20 mm. Automatic Distance requires a
touch at X−16.5, so X=10 is refused. Move to X=100, Y=80 and set material
Distance 10 mm for the normal case. Default material Distance 23 mm corresponds
to raw probe 298.3; operator Distance 10 mm corresponds to 168.3. These are
model values, not sensor calibration or physical accuracy evidence. The
`auto_probe` advanced action explicitly sets raw/error inputs for diagnostic
and frozen-reference cases.

## Position in Lasercraft

The app polls the correlated GET position operation at most twice per second on
its retained instruction transport. The current connection epoch and transport
owner guard every result. Exclusive operations take precedence; passive
telemetry never grants homing, placement or job authority. Observations expire
after two monotonic seconds, and disconnect clears the marker. A correlated
unsupported getter suspends telemetry for that owner without disconnecting the
otherwise healthy device; transport ambiguity still retires it.

A thin red plus and bottom readout use the same bed transform as document
geometry. The shared read action `hardware_position_status` exposes the same
nullable observation to attached CLI/MCP. This does not introduce an app motion
command: manual carriage movement comes through the independent simulator
operator.

The marker represents machine head coordinates. The simulator models
millimetres on a 300 × 300 bed. Physical protocol units and registration to the
optical crosshair have not been qualified; the UI says the optical offset is
unavailable. There is no claimed G-code physics, camera scene or complete
Studio parity here.

## Communications and bounds

The native window enables bounded raw application wire recording. Headless runs
can enable it with `--record-wire`. This creates private `wire.jsonl` and a
shutdown `wire-summary.json`. Records retain application WebSocket payloads and
accepted encrypted discovery datagrams, direction, timestamps, byte count and
SHA-256. They are not TLS or packet captures. The raw capture has a 32 MiB cap
and counts dropped records after it fills. Raw evidence can contain credential
fields and must remain private.

The live GPUI log uses a separate redacted summary: source ring 1000 entries,
at most 100 per reply and detail limited to 2048 characters. Gaps are visible.
Pause, clear and Follow affect the view only. JSON credential keys are redacted
before display. The out-of-band operator socket has bounded commands and
replies and listens only on loopback.

## Acceptance scope

The private `native-runner` launches the Rust binary and its GPUI operator
window. Acceptance requires actual pointer and keyboard actions in that
native window, followed through the simulator protocol into the app, with
screenshots and process revisions recorded. Core tests and operator queries alone do not prove native interaction. Verification
records must retain failed runner attempts and known limits.

## Real-time processing and toolpath preview

Normal GUI and headless runs use a monotonic real-time clock. `--manual-clock`
selects deterministic operator-driven time for regression tests; readiness records
`clock_mode`. Advance fast-forwards either mode. The clock runs independently of
client notification sends. Prepared work waits for physical Start, Pause freezes
path progress, Resume retains elapsed work, and Stop freezes the current position.

The left panel contains the canvas and labelled Machine controls below it.
The front panel shows a status lamp, round + button and silver Start/Stop button.
During Mark area collection, + captures the confirmed head position through the
existing operator API: `vendor_mark_point` for vendor calibration, `mark_point`
for the model marking adapter. It is disabled outside collection. Move the head
on the bed or with XY inputs before capturing. Focused Enter/Space use GPUI's
single activation route. The silver button starts a prepared job/frame, repeats a completed frame, stops
running motion and resumes paused motion, matching the app's "use the device to
resume" guidance. Pause job/Resume job, Stop job and +10 s remain simulation
controls. Every control keeps its place; unavailable actions are disabled. The
preview caption above Machine controls has a fixed height, so a job starting or
finishing never moves the controls. These simulate machine controls, not log playback.

The LED is explicitly modelled: existing green/amber status colours, flashing
blue during marking collection or waiting for Start, and grey while disconnected.
The one-second visual cycle uses monotonic wall time, so it flashes even when the
simulation clock is paused. The reference photo establishes the front-panel order
and button appearance; exact hardware colours/cadence remain unqualified. The bed keeps a normal arrow
pointer and uses a closed hand during dragging.

A compact text log fills the right panel: one timestamped line per message,
click to expand redacted details, Follow and Clear. Scrolling disables follow.
There is no separate log Pause/Play control.
Routine head MODE_REPORT notifications and model diagnostic status messages are
hidden from this readable history, with a cumulative hidden count. Marking points,
commands, refusals and processing transitions remain visible. Wire frames and
notification cadence are unchanged, and bounded exact captures retain telemetry.
The 100 ms simulator notification interval is modelled, not measured firmware timing.

The independent toolpath reader consumes the actual transferred ZIP's describe.json
and 1-laser_gcode.txt, or uncompressed framing G-code. It supports one Laser task,
one cycle, G0/G1 XY, absolute/relative metric/inch modes, feed, laser enable/power,
dwell and the observed block offsets/controller header envelopes. The canvas shows
completed/partial laser segments in grayscale as execution advances; the red marker
and protocol position follow interpolated motion. Travel moves are not drawn as
laser marks. Lifecycle duration uses this same geometric timeline, including a
modelled rapid speed where the file does not set one. Acceleration, focus travel,
laser/material physics and exact Studio estimate parity remain unqualified.

Unknown motion, rotary moves, missing feed or unsupported task envelopes make the
preview explicitly unavailable. An otherwise accepted job retains the pre-existing
10-second synthetic lifecycle fallback, visibly labelled; unsupported commands are
never drawn as if understood. Limits: 2 MiB compressed/decompressed toolpath input,
16 KiB per command line, motion within the 300 × 300 mm bed and a 24-hour timeline. There
is no separate line-count or segment-count cutoff: the byte limit bounds retained
geometry. Existing
transfer validation/ownership/digest limits still apply independently.

Trace darkness is a display heuristic: nominal power is S/1000 and the grayscale
response is adjusted around a 20 mm/s display reference. Full power draws black;
a few percent draws light gray, darkening as feed slows. This does not distinguish
Cut/Score/Engrave labels on the wire: identical power/feed paths look identical.

Status queries include only playback metadata and a monotonic preview ID. The
operator `request '{"action":"preview"}'` fetches the first geometry page explicitly.
Optional `offset`, `limit` (1–1024) and `id` select a page; replies include
`total_segments`, `offset` and `next_offset` (null on the final page). A stale ID or
offset beyond the end is refused. GPUI fetches pages in the background, requiring
the same revision and total count throughout, and caches geometry until its ID
changes. Individual replies retain the 1 MiB operator budget. Start re-evaluates the
original G-code from the current carriage position, including relative moves.

There is no faint drawing of future cuts. Completed strokes accumulate into a
fixed 1024 × 1024 transparent raster using tiny-skia, with a temporary current
partial stroke. Updates visit only newly completed strokes and run on GPUI's
background executor; ordinary repaints draw the cached image, grid and crosshair.
New job/rebase identities and elapsed-time rewinds clear stale marks. Raster
resolution bounds display memory and scales with the viewport; it does not limit
the number or precision of timeline segments. Position lookup uses binary search.

## Consecutive jobs and completed availability

A finished job retains its completion event, task identity and simulated trace.
The runtime getter projects completed hardware as available P_IDLE so the pinned
Studio idle guard admits the next upload. This is a source-compatible simulator
policy, not a newly captured physical-device timing guarantee. The WORK_FINISHED
event still carries the completion projection P_WORK_DONE.

The existing admitted owner can prepare the next job (including vendor Distance,
marking and air-assist settings). Once its connection actually retires, a newly
admitted owner can prepare idle hardware with no retained transfer. Active
negotiation, receiving, completed-unconfigured transfer, prepared, running, paused,
marking, measurement and firmware reservations remain exclusive. A new accepted
upload clears the old preview and elapsed time before the new path is displayed.
No upload, configuration or completion operation invents a software Start endpoint.

Front-panel verification: [17 October historical evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-front-panel-20261017/README.md),
[18 October Rust native acceptance](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-front-panel-rust-20261018/README.md).

## Front-panel regression contract

The LED, round + and silver Start/Stop follow the order in the owner's machine
photo. The + control captures a point only during an active marking session.
The silver control starts prepared work, stops running work, resumes paused work
and permits another frame after framing completes. Pause/Resume and Stop job are
separate secondary controls that are always laid out.
The LED alternates modelled blue `(51,139,255)` and unlit `(200,208,213)` while
waiting or marking, independently of the manual motion clock. These colours and
cadence are simulator behaviour, not measured firmware behaviour.

A maintained native acceptance journey must prove:

1. Clicking disabled + outside marking leaves marking absent.
2. Independent TLS setup enters vendor calibration; native bed movement and +
   deliver the observed X/Y in one MODE_CHANGE event. Focused Enter delivers
   exactly one additional event, with no duplicate after a settling interval.
3. Saved LED samples include both specified colours while the motion clock is
   unchanged. A static or unrelated changing colour must fail the observer.
4. Independently prepared work starts and stops through the same silver button.
5. The pinned asymmetric zero-power frame completes through native advancement,
   then starts again and stops using the silver button.
6. Controls remain visible and locatable at 1120×780, 620×520 and 1500×940.
7. Setup owners exit successfully, calibration is released, all owned processes
   are reaped and the private runtime is removed.

TLS preparation is explicitly setup; operator observations cannot replace native
input for the claimed actions. Retained-frame observers must reject blank and
wrong-state controls. This contract does not establish the application's full
Mark area workflow, host Wayland behaviour or physical results.
