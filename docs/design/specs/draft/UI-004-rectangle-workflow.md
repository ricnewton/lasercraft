# UI-004 — rectangle creation and selected state

Status: draft behavioral observation, not yet approved for implementation. Observed 9 October 2026, Windows Studio 1.9.11, English, 1920×1080 guest display; Windows AppliedDPI registry values were 96. App content ends at y=1032, above the taskbar. Studio viewport zoom displays 295%. M1 Ultra is connected/Ready, but no hardware action was invoked.

## Observation sequence

1. Home → New project tile at (399,472) opens an empty Untitled project with a square grid. Origin is approximately (411,107), grid end (1296,993), ruler extent 300 mm. This is a viewport observation, not a verified hardware bound.
2. Click the rectangle-shaped left rail button at (26,326). It highlights. No menu appeared in the captured state.
3. Drag from screen (559,255) to (854,402). Release creates one selected rectangular outline. Selection bounding box coincides with that drag region; handles appear at corners and edge midpoints, with a rotation handle above the top midpoint and four inset circular controls. Their behavior is not established by appearance.
4. A floating white contextual toolbar appears above the grid, approximately x578–1110/y73–133. Its visible fields show X=50.03, Y=50.03, W=99.97, H=49.81, rotation 0°, another curved-corner field 0, and a lock control between width and height. Controls are labelled Arrange, Align, Reflect, Edit, Offset. No field or control action has yet been tested.
5. The right sidebar gains a Rectangle section below existing device/material/distance controls. It shows Output enabled; Score selected alongside Engrave/Cut; User-defined; Click to start grid test; Power (%)=1; Speed (mm/s)=20; Pass=1; Kerf offset and Defocus disabled. These are observed defaults only, not safe settings or tested process behavior. No processing control was pressed.

The initial prototype's geometry inspector placement differs from this reference floating toolbar. This is a concrete UI fidelity gap. The selected-object process sidebar must also be represented before claiming this state matches. Unsupported physical operations must remain unavailable in the prototype.

## Private references

Screenshots are review evidence only, not production assets or approved implementation exports:

- `/var/lib/lasercraft-re/observations/UI-004/lasercraft-ui004-empty.png`
- `/var/lib/lasercraft-re/observations/UI-004/lasercraft-ui004-rectangle.png`

SHA-256 empty: `192ce54ea4d2b46c9f9fc8a936d6cf30b4099a98e0638069415d4b1b030b549f`. SHA-256 selected rectangle: `2440e3401893ffef0bac29fbef0e79ee3bad058a0542164f905f3c169a0edb4e`.

Pending: reviewer signoff, direct per-window DPI confirmation, numeric-edit and aspect-lock behavior, undo/redo, path workflow, tooltips/shortcuts, comparison rendering. The unsaved reference document contains only the synthetic rectangle from the stated drag.

## Numeric width and aspect-lock experiment

With the selected rectangle above, clicking W, selecting its text and entering `120` followed by Enter changed W to 120 and H to 59.8; X/Y remained 50.03/50.03. This is consistent with preserving the original aspect ratio while anchoring the top-left. The default lock was engaged in this session. Clicking bottom Undo (tooltip `Undo Ctrl+Z`) briefly showed Loading and then restored W=99.97/H=49.81 and the original bounds. Next, clicking the lock to its disengaged state and entering W=120 changed width while H remained 49.81; X/Y again stayed fixed. Other anchor modes, multi-selection and invalid numeric entries remain untested.

Private comparison screenshots and SHA-256:

- `lasercraft-ui004-width.png`: `d19de8999412d78daae8ce865c7b04303fcc78c872ebf6ce729413711b207d1d`
- `lasercraft-ui004-undo.png`: `e68b335309f7404a495843db56444308a5b8d57a4e6e816781985b5953fd4df9`
- `lasercraft-ui004-unlocked.png`: `cc71e895106afe5a3667128e213a08c0e0e77b17d3ca468312aa26e9c2107642`

All reside in the same private UI-004 evidence directory. These three observed actions can support a narrow reviewed behavioral contract; they do not qualify every toolbar control.
