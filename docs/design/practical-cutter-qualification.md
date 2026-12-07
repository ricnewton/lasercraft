# Practical M1 Ultra cutting and marking qualification

Priority agreed17October2026. Deliver the current GPUI ordinary SVG/material/
placement/Distance/framing/Process workflow on the owned M1Ultra20W, then physical
Mark Area. This milestone does not complete the broader Studio/native/simulator
parity backlog. Reflect acceptance is parked, not silently passed.

## Existing physical entry points

Source-reviewed at410ba24a. Framing already has typed local attended review, arm
and configure controls in its body for reviewable physical candidates. Process
has a Retained placement branch in Details with measured Distance, explicit
accessories, candidate/path review, fresh runtime, physical declarations and
local Record/Arm/Configure. Ordinary Start checks the armed retained candidate.

Both admission paths require the supported Guest profile, expected device
identity, endpoint/certificate and live owner/connection epoch. Runtime and
placement/position must be current. Permits are single-use with bounded expiry;
Private profile is not this supported attended route. Current review cannot be
reconstructed from old approvals, a simulator flag or an arbitrary serialized
permit. A real-button Start remains the operator action.

These controls exist; a source review alone does not prove the current normal
journey usable. The current offline acceptance must exercise the local review
branches and stale/expired/reconnected refusal, as well as simulator lifecycle.

## Mark Area missing physical contract

`vendor_marking_endpoint_authorized` in src/device.rs deliberately admits
only an authorized simulator endpoint. A physical Guest profile fails that
predicate; Private is explicitly false. start_vendor_mark_area refuses with
m1_mark_area_not_qualified before dispatch. There is no attended physical Mark
Area permit entry. This is unfinished functionality, not an owner setting.

The existing source-derived request family is PUT/v1/peripheral/param with
type calibrate_area and action exit/enter. Physical facts still unqualified:

- enter/exit acknowledgement envelopes and content;
- marking MODE_CHANGE outer route, method and timing;
- capture gesture/button duration;
- entry/exit firmware states;
- coordinate units, origin and calibration;
- listener teardown/remount behavior.

An idle MODE_REPORT is not a capture sample. Exhaust retained source/captures
first, then define a narrow attended observation to fill actual remaining gaps.
Do not remove the admission refusal to discover firmware behavior accidentally.

Add an explicit local attended Mark Area authorization bound to identity,
endpoint, owner/epoch, current runtime and marking session. Expiry, revocation,
uncertain-exit retirement and reconnect must be specified and tested against an
independent corpus before a physical trial. Never synthesize point observations
from Lasercraft's own region reducer.

## Acceptance order

1. Refresh the current-build native driver from actual measured controls. Import
a practical SVG, select3mmBirch, apply90percent/6mm_s/1pass and retain correct
settings through save/reopen. Preserve rejected/unsupported SVG diagnostics.
2. Exercise placement/Distance/framing/Process/local review branches through actual
GPUI input on the independent simulator; CLI/MCP observe the same document.
Independently inspect received zero-power frame and cut archive.
3. Prepare exact candidate, complete approach/cut/return travel, setup and current
Distance; obtain fresh owner attendance/physical facts/authorization only when
software is ready. Verify framing, then physical-button cut and actual outcome.
4. Resolve Mark Area physical evidence and implement its typed attended boundary,
then simulator/native acceptance and narrowly scoped attended qualification.

No historical hardware approval is revived by this plan. No owner display is
used by automated tests; all fixtures/builds/evidence stay on persistent SSD.
