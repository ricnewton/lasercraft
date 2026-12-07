# Ordinary Framing panel

The Framing view uses the pinned Studio waiting dialog's Tips header, device-button
illustration/guidance area and persistent footer. Header/footer never scroll with
the body. IDs, hashes, exact G-code and connection-profile diagnostics are optional
Details. Actionable errors and uncertain outcomes stay visible. Physical-device
review declarations remain required body content, not optional diagnostics.

Reference: [retained Studio waiting state](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-framing-20261015/frame-waiting07.png).
That reference establishes the configured waiting layout; it does not establish
Lasercraft's preconfiguration views or physical readiness from an acknowledgment.
Our illustration is independent vector artwork, not the vendor's device rendering.

## Explicit preparation

The current sequence is Read head position → Prepare framing → Continue on the
simulator, or the existing mandatory physical review/Arm/configuration path.
These preconfiguration views are local adaptations. Automatic one-click
preparation requires a separate cancellable-intent contract; this panel does not
start a new read, prepare, upload or retry merely because it renders.

GPUI derives each primary action from the current FrameUi document, connection,
position, candidate, attempt and pending-control state. The event handler checks
Scene and derives capabilities again before calling existing guarded actions.
A stale event cannot invoke the next phase. Stable modal focus handles and
Tab/Shift+Tab navigation cycle through available Details/footer controls. Keyboard
activation uses the toolkit's single click route; a parallel Enter/Space handler
would activate twice. Expanded diagnostic and physical-review controls retain
their existing accessibility limits.

## Configuration and exit

Tips requires the current attempt/candidate/connection binding and correlated
configuration acknowledgment, including plan/program hashes. It explicitly says
execution has not been observed. Simulator guidance refers to its separate
operator button; it does not establish firmware behavior on the real machine.

**Framing completed sends the existing guarded Stop.** It is not a dismiss action.
The panel remains visible while the control is pending and shows its actual
terminal outcome. Back to editor is unavailable during active/pending work; it
becomes available after terminal settlement. Stop acknowledgment does not prove
physical rest. Transfer cancellation remains a distinct guarded control.

The retained frame owner retires after terminal completion. Another operation
requires explicit GUI reconnect. The footer offers Reconnect only for a
configured, disconnected session with no pending work and a dismissible frame;
it calls the existing connection controller. Recovery does not require finding
a Connect link in diagnostic text. On an explicit Framing entry after reconnect,
only a terminal local view from a prior epoch may be dismissed, with no pending
connection/read/prepare/control work. The authoritative shared receipt remains.
Same-epoch, disconnected, active and pending cases cannot silently reset the
view. The panel explains reconnect/reopen recovery; this is not automatic-repeat
parity.

While Framing is open, passive editor head-position requests must not compete
with its explicit Read head position or attempt actions. Cached hardware status
still updates, and an already-pending request remains subject to the shared
connection guard. Returning to the editor restores ordinary passive polling.
Publishing a prepared result also distinguishes unavailable metadata from a
changed source. A transient lock retries publication with a bounded wait; it
does not repeat preparation. Timeout or an actual changed binding refuses the
result, and a replaced ticket cannot affect its successor.

## Acceptance

Require real GPUI SVG import, whole-design frame preparation/configuration,
independent simulator zero-power preview/motion, native Stop, refused restart,
owner retirement and explicit GUI reconnect, then ordinary Process/upload and
operator Start through completion. CLI/MCP inspect the same live document; they
must not seed the claimed GUI actions. Check footer reachability and body scrolling
at 1100×740 and 1400×900, real single keyboard activation, unchanged artwork,
actual received frame/task bytes and owned-process cleanup.

[Verification](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/compact-framing-20261017) records actual outcomes
and remaining limits. This contract does not claim full Studio visual parity,
physical framing/cutting, or general automatic preconfiguration.
