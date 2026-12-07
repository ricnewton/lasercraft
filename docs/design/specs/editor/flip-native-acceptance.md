# Native Flip acceptance

The full ordinary workflow remains open until observed native actions establish
it. Controller tests and the historical measure-only run cannot qualify menu,
keyboard, input-focus, persistence or rendered parity. The source-derived behavior
is recorded in the retained Flip contract.

Use the [synthetic nine-kind fixture](../../../../tests/fixtures/native-flip/README.md)
and its frozen literal horizontal/vertical expectations. All object payloads,
processing settings, nested groups and ordering must survive. Compare complete
JSON structures, allowing only an absolute numerical tolerance of 1e-9; booleans,
field presence, strings and array ordering remain exact. Expectations must never
come from post-action readback or production transform/bounds helpers.

| Gate | Required observable result |
| --- | --- |
| FL-N01 | Native Open on a fresh empty document equals the initial snapshot and is clean. |
| FL-N02 | Select all includes the exact ordered roots, including the nested group. |
| FL-N03 | Both Reflect menu rows are visible/enabled; toolbar and row hover explanations appear at 1100×740 and 1400×900. |
| FL-N04 | Both menu axes at 1100×740 and Shift+H/V at 1400×900 produce their literal expected document, preserve selection and add exactly one revision. |
| FL-N05 | One Undo and Redo restore exact snapshots; the second same-axis Flip restores the source with one revision per action. |
| FL-N06 | Focused numeric input consumes shortcuts; an invalid blank draft prevents Flip through menu and shortcut, preserving document/revision; refocusing that field and pressing Escape restores editing. |
| FL-N07 | Observed keyboard focus traversal reaches Reflect, and Enter opens its rows. Guessed Tab counts do not qualify this gate. |
| FL-N08 | Native Save As records the reflected project, clean session and file digest. |
| FL-N09 | A separate fresh app process natively opens that actual saved file and retains exact reflected state and usable menus at both viewports. |
| FL-N10 | Real CLI/MCP observers agree with native document state; no observer substitutes for a claimed native edit. Simulator state/trace show no job operation. |

Use the topbar X field for FL-N06: the synthetic fixture has Output disabled, so
a disabled Power field cannot prove numeric-input handling. Measure its hit area,
focus and invalid-draft presentation on the current build before qualification.
Record real actions, screenshots, source/binary/fixture identity, session identity,
viewport, failures and cleanup through the private Rust runner. Never automate the
owner's desktop or attach a physical device for this editor journey.

Passing FL-N01–10 proves this native editor fixture, not matching-state Studio
rendering or full ordinary Process output. Those broader gates remain required
by the retained contract and active parity goal. Current rendered geometry must
not be replaced with a cached Studio image. A measure-only driver must say so;
prepared code and snapshots alone are not acceptance evidence.

18 October 2026: FL-N01–10 passed for this fixture through private measure04,
full03 and cold02 runs. [Evidence, failures and exact scope](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/flip-native-rust-20261018/README.md).
Studio-rendered comparison and Process-output gates remain open.
