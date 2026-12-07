# Details dismissal during path playback

This is a local dialog recovery contract, supplementing the ordinary Process
acceptance and existing fixed Details header/footer checks. It does not establish
matching-state Studio visual parity.

| ID | Required behavior | Proof |
| --- | --- | --- |
| DP-01 | Native Process and path review lead to Details; native Play starts the same prepared preview generation. | Private GPUI journey with read-only shared-controller observations. |
| DP-02 | Native Back to editor pauses the playing Path preview before dismissing Details. | Editor pixels, unchanged document, same generation and advanced control revision with playing false. |
| DP-03 | Escape provides the same guarded dismissal from a newly prepared playing Path preview. | Same observations, independently exercised via keyboard. |
| DP-04 | Preparation after dismissal can still upload and finish through the standalone simulator. | Full existing clipboard-to-Process journey, independent archive oracle and real CLI/MCP agreement. |

A generation replacement, unchanged control revision or still-playing preview
must fail the dismissal oracle. Observe actual native actions; do not seed preview
or dialog state through CLI/MCP.

The local asynchronous Pause path is distinct from closing while another viewer
command is already pending. Without an observed pending callback, this journey
must not claim that separate race. Transfer cancellation, delayed upload closure,
full keyboard navigation, larger viewports and rendered Studio comparison retain
separate acceptance requirements. No physical device operation is involved.

[Fresh native evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/details-playback-20261018/README.md)
qualifies DP-01–04 at1100×740. The broader limits above remain open.
