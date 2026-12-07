# Vendor planar automatic Distance adapter

Implemented as a bounded independent model, checked against the
[27-case original-source corpus](../../../tests/fixtures/protocol/vendor-distance-corpus.json). This supplements
`/simulator/automatic-distance/v1`; it does not replace or broaden that adapter.
No real Studio automatic-Distance UI or physical measurement is claimed.

## Exact commands and results

All commands require the existing guest admission and valid instruction envelope.
Only the tuples below are added; existing position and runtime reads stay pure.
Unknown fields, methods, actions, types and general head-movement requests are
refused before state mutation or fault consumption.

| Operation | Method / path | params | data | Result data |
| --- | --- | --- | --- | --- |
| Attitude | GET `/v1/peripheral/param` | `{type:"attitude"}` | `{action:"get"}` | `{attitudeState:0\|1\|2}` |
| Touch move | PUT `/v1/laser-head/parameter` | `{canOpenGap:false}` | `{action:"go_to",waitTime:2000,f:8400,x,y}` | `{}` |
| Probe | GET `/v1/peripheral/param` | `{type:"workhead_ZHeight"}` | `{action:"get"}` | `{value,error}` |
| Absolute return | PUT `/v1/laser-head/parameter` | `{}` | `{action:"go_to",waitTime:1000,f:8400,x,y}` | `{}` |
| Relative recovery | PUT `/v1/laser-head/parameter` | `{}` | `{action:"relative_motion",waitTime:300,f:8400,x:16.5,y:0}` | `{}` |

These are source-derived request tuples and source-consumed reply fields; motion
acknowledgement data `{}` is modelled because the original caller ignores it.
The existing generic response envelope carries correlated transactionId/code/data.
The sensor datum, actual acknowledgement body/duration and physical result remain
unknown. GET probe is stateful despite its method name.

Touch requires idle/no transfer/no marking/no other automatic attempt, compatible
20W head, interlock, all existing auto_guards and attitude0. It snapshots current
position and checks the exact rounded target X−16.5,Y (three decimals) within the
model0..300mm bed. DefaultX10 would yield−6.5 and is refused; set operator XY100,80
for the qualified normal case. Attitude/position/runtime queries never create or
advance an attempt. Process accessory flags, machine lock and startup homing flags
remain separate from the explicit auto_guards model controls.

Probe requires touched state and the same owner; one probe per attempt. It uses
operator `auto_probe` raw/error values. By default these follow the material
Distance: 3 mm gives raw98.3; setting Distance10 gives raw168.3/error0. Explicit
`auto_probe` remains available for fault and frozen-corpus cases. Source errors4/7 (or corrected raw below−1)
expect inverse relative recovery;6 ends without recovery;0/8 numeric success
expects absolute return. Source raw168.3 computes Distance10. Source raw408.3
computes34 and requests return; the device simulator neither clamps that reading
nor writes the client's focalLen. Ordinary preparation range validation is separate.

Absolute return uses stored **unrounded** original XY. Relative recovery adds
16.5,0 to the recorded **rounded touch** XY: original100.1234,80.1234 →
touch83.623,80.123 → absolute100.1234,80.1234 OR relative100.123,80.123.
Model acknowledgement changes position, not a physical-confidence assertion.
Operator movement is refused while an automatic attempt owns the carriage.
Subsequent vendor stages also check the saved geometry snapshot.

## Ownership, deadlines and faults

The model automatic operation has an adapter discriminator; legacy and vendor
adapters cannot start or progress one another's attempt. A vendor operation adds
`adapter:"vendor"` and `deadline_ms` to the existing operator automatic_distance
snapshot. Its internal attempt label is diagnostic, not a wire token. Marking and
upload remain mutually exclusive with an active automatic operation.

The virtual deadline is clock+15000ms at accepted touch and each accepted stage
transition. At clock>=deadline the owner is retired, the socket closes and the
recorded position remains. Reads, malformed/refused commands and unrelated traffic
never refresh it. The deadline is model policy derived from descriptor timeout,
not measured firmware timing. Normal acknowledged return/recovery (or error6 reply)
ends the attempt and permits normal owner reuse.

Ambiguous fault, expiry, reset or loss of a held response retires the instruction
owner and requires reconnect. There is no same-generation replay-deduplication
claim: the wire has no attempt token, so a fresh-looking identical request after
normal completion cannot be distinguished from arbitrary replay. No implicit
retry, return move, durable recovery or invented vendor cancellation is added.

Existing auto_fault stage injection applies after exact validation. `refuse`
returns a typed negative reply without changing the operation. `disconnect`
retires before executing the stage; timeout and other ambiguous fault injections
retire after the accepted model stage, with no hidden recovery. Wrong-id and
malformed/probe-null/string faults can first emit their deliberately invalid reply;
the old socket still closes. These are model tests, not observed firmware errors.

`auto_hold`/`auto_release` hold and release probe replies; position/stage already
reflect the accepted probe. Expiry/reset/close wakes or cancels the wait. A late
release cannot deliver into a replacement owner or mutate its attempt. There is no wall-clock measurement timeout: a held reply remains pending until
operator release, virtual expiry, reset, owner close or simulator shutdown. The
explicit process lifetime remains separate infrastructure, not a measurement
deadline.

Coordinates and sensor inputs reject booleans/nonfinite/oversized integers before
conversion. Existing operator auto_probe now bounds raw values to±1,000,000 to
avoid float/Decimal overflow; this is an explicit model-input limit, not firmware
sensor validation. Error inputs remain exact integers0/4/6/7/8. Operator move
checks the existing0..300 bound before math.isfinite. JSON NaN/Infinity are invalid
at the parser boundary and close the instruction connection; finite huge integers
receive typed refusal with unchanged operator snapshot.

## Evidence and remaining scope

[Implementation evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-vendor-distance-implementation-02/README.md)
records nine focused real-process TLS/WebSocket checks. The prior packet
records the75 unchanged regressions; this correction removes only the unintended
wall-clock cutoff and adds the >16-second held-reply discriminator.
Thirteen actual reply sequences are fed to the original descriptor, V2 merge,
executor, move helpers, measurement/button/status consumers and match the frozen
source corpus. GET data preservation and JSON negative-zero normalization are
explicit in that check; no simulator/application parser or reducer is imported.

The model does not supply arbitrary head movement, other tools' Distance, raw
physical datum, accuracy, homing/measurement actuation or guaranteed recovery.
Actual Studio UI qualification is a later isolated trial. Vendor marking,
file-only transfer recovery, camera/media and firmware remain unfinished; passing
this adapter does not complete the Distance family or the full simulator.
