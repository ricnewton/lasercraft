# GUI direction: GPUI

Status: accepted, 10 October 2026.

The owner tested all three native prototypes and ranked GPUI first, Iced second,
and egui third. GPUI is the implementation direction for the Linux application.
It best matches the desired Studio layout and controls in this evaluation. The
owner confirmed all three launch after the native window/Wayland corrections.

The prototype is an independently authored shell on GPUI Kit 0.7.1's base stack,
which pins a GPUI pre-release snapshot. It does not yet use the Kit's styled
component catalog. The first integration now owns the shared application session;
settings, modes and Undo use the same guarded controllers as CLI/MCP. This does not declare full
framework qualification or Studio parity. Evidence and limits are in
the comparison.

The shared-session integration has revision-guard regression tests. Next verify
the live process journey and qualify real SVG canvas
geometry, resize/pan/zoom, numeric input, focus and keyboard behavior, and larger
path fixtures on the host. Port existing supported workflows with regression
evidence before retiring the current presentation. Keep device I/O and preparation
as background operations; prototype progress is simulation only.

The detailed execution order lives in the ignored
`docs/working-documents/development-plan-2026-10-10.md`: GPUI integration alongside
independent SVG importer and upload-transport slices, then the attended SVG cutting
milestone, MCP workflow expansion and visual polish. Full Studio parity remains
longer-term work. Astra reviews consequential design choices and repeated blockers;
Sol/Luna perform bounded implementation and verification tasks.
