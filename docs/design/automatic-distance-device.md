# M1 Ultra planar 20W automatic Distance

The ordinary Auto-measure action uses the shared session controller and retained
pinned guest instruction owner. A connected, identified M1 Ultra with 20W power
can use the vendor measurement sequence. The explicitly authorized simulator
profile retains its separate model-only route; ordinary device enrollment never
grants that authority. Both paths use the same document, preparation revision,
connection epoch, cancellation and busy guards.

## Device sequence

Source-derived requests are independently encoded in `transport/vendor_distance.rs`.
Before motion, read idle runtime, reset interruption, safety key, cover,
drawer/riser support, installed head, homing state (or Home first when the reset
was interrupted), absolute position and attitude. Unknown or refusing values stop
the attempt. Reset interruption being false is not evidence of completed homing,
so homing must read inactive before the probe move, as for a jog. Supported head fields match the observed
corpus: driving 3, drived 41, drivingLock 1, drivingError 0.

Move to X minus 16.5 mm, Y unchanged (probe coordinates rounded to three decimals),
read workhead_ZHeight, and apply the pinned planar correction: raw / 10 minus
6.83, rounded to one decimal, clamped at zero. Both positions must be inside the
300 mm bed. On success, return to the original absolute XY, then require a fresh
settled position and idle state before publishing a finite Distance of 0–33 mm.
The original return coordinates are not rounded. After one acknowledged return,
admit position/status reads for at most 15 seconds, with no motion replay. Require two readings
at least 100 ms apart within 0.5 mm on both axes, then idle runtime. Jog uses the same
check. The comparison adds only
single-precision coordinate representation error (f32::EPSILON times the sum
of absolute compared coordinates), so a represented 0.5 mm difference is not
rejected as 0.5000004 mm. A busy
runtime continues position sampling so later drift resets the settled pair.
Each admitted read retains its full 8-second response budget, so the bounded
settling phase can take up to 23 seconds. Do not shorten the last request to the
few milliseconds left in the admission window; that creates a false transport
timeout. Once admission expires, send no additional request.
These are local verification limits, informed by the [attended 11 October jog](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/attended-ui-preparation-20261011/README.md):
its early post-acknowledgement position was still travelling, and its later X was
39.98 for a requested 40.00. The [24 October retry](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/distance-timeout-20261024/README.md)
then returned 110 valid samples, settling at X17.3599987 for requested X17.4200001.
That observed 0.0600014 mm offset exceeded the former 0.05 mm threshold. In the
6 December attended session the real machine read back 0.06 mm short in X and
0.2 to 0.36 mm short in Y after +10 mm jogs, so the former 0.1 mm threshold
reported correct moves as failures ([#236](https://github.com/ricnewton/lasercraft/issues/236)).
The 0.5 mm threshold accommodates that evidence; it should be re-measured with
1, 10 and 50 mm steps in both axes at the next attended session.
These limits are not a claim of physical positioning accuracy.

A probe error, ambiguous response, timeout, cancellation or lost owner cannot
publish Distance. No automatic retry or speculative inverse motion is sent.
Ambiguous post-motion failure retires the connection and marks position unknown.
Preflight refusals retain the connection. A sequence of valid replies that cannot
confirm the return or idle status also retains its healthy connection, without
publishing Distance. Unknown-position failure revokes any earlier automatic
Distance in the shared controller, consistently for GUI/CLI/MCP; a newer manual
override remains protected by revision guards. Requested/last observed XY,
elapsed time and sample count remain in the attempt diagnostics, even when a
later request fails. Return acknowledgement is published immediately after the
correlated return reply. The last 64 fixed-route exchanges retain stage, request
ID, elapsed time, error origin and response data capped at 2 KiB each. Send,
receive and heartbeat timeouts are distinguished; no credentials are recorded. An over-limit successful measurement
returns the head but does not publish an unsupported value.

## Home and jog

Home and the jog arrows beside Distance use the same guarded attempt. Before
any motion both read idle runtime, safety key, cover, drawer/riser support,
installed head and homing state; a jog also refuses an interrupted reset (Home
first). A jog reads the absolute position, adds the requested step and sends
one Studio checked move (`go_to`, waitTime 1000, f 8400) only if the target is
inside the 300 mm bed. It then settles exactly like the Distance return above.
Home clears Distance; a jog keeps it (the head moves over the same material)
but clears placement and prepared jobs. The jog tuple matches the attended
11 October Studio jog; Lasercraft's own jog has only been verified against the
simulator.

Distance belongs to the machine and its material, not to a project tab.
Switching tabs keeps it when both projects have the same material (or none) and
the device setup is unchanged; a value is remembered per material otherwise.
The preparation revision still advances so older bindings go stale.

## Provenance and presentation

Internally, manual, simulator automatic and device automatic provenance remain
distinct. Automatic authority is invalidated when its owner is retired. The UI
calls either successful measurement “Auto-measured Distance”; engineering test
terminology does not belong in ordinary device controls. This change does not
relax physical processing, marking, upload or framing admission.

## Evidence and limits

Wire tuples and guards come from the pinned vendor-distance, machine-lock,
homing-calibration and process-accessories corpora in
`docs/protocol/simulator/`, with source analysis in
`lasercraft-research:notes/docs/research/xtool-auto-distance-request-and-recovery-boundary.md`.
Standalone test-device success establishes interoperability with that independent
model, not physical sensor accuracy or firmware qualification. Strict source
field representations may refuse an unobserved firmware variation; investigate
its actual reply rather than weakening guards speculatively.

## What the measured Distance is relative to

The planar correction is the only adjustment. Riser and baseplate state feed
the support check (baseplate present, or riser present with its door closed)
and never change the number, as in xTool Studio's laser-plane mode. The
firmware's `workhead_ZHeight` zero follows the fitted support, so the same
material reads differently on different setups. Attended readings:

| Date | Setup | Material | Raw | Distance |
| --- | --- | --- | --- | --- |
| 7 Dec 2026 | Riser read on, baseplate not detected | 3 mm scrap | — | 26.2, 26.0 mm |
| 8 Dec 2026 | Riser with honeycomb, baseplate not detected | 3 mm birch ply | 329, 321 | 26.1, 25.3 mm |

Rich confirmed 26.1 mm is right for the riser and honeycomb setup, and the
3 mm joint fit test cut cleanly through at 25.3 mm
([#38](https://github.com/ricnewton/lasercraft/issues/38)). A reading of about
26 mm on that setup is expected, not a fault.
