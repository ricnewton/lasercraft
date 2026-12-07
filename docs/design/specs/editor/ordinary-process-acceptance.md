# Ordinary Process robustness acceptance

This contract supplements the pinned STUDIO-04 preparation/layout inventory and
simulator-led workflow reset. It is not a replacement for broader Studio parity.
Native checks use actual GPUI input on a private display and independent simulator;
SessionClient observations do not establish CLI/MCP adapter acceptance.

| ID | Required behavior | Current evidence |
| --- | --- | --- |
| OP-01 | A mode click survives transient session contention and applies at most once to its original document/selection. | Real-lock `processing_mode_busy_click_retries_once_and_preserves_selection`; native ordinary journey. |
| OP-02 | A newer mode choice supersedes a pending choice; stale callbacks, selection changes, cancellation and timeout cannot apply it to another state. | `processing_mode_newer_click_replaces_pending_mode`, `processing_mode_busy_click_cannot_retarget_or_outlive_deadline`. |
| OP-03 | Native SVG import, Cut, Birch material, Distance, Framing/Stop/reconnect and explicit placement lead to ordinary Process. | [Native lifecycle](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/ordinary-lifecycle-rust-20261018/README.md). |
| OP-04 | Upload waits for operator Start; Continue waits for operator Resume; Pause/completion retain the attempt; Finished returns to unchanged artwork. | Same native lifecycle, standalone simulator manual clock. |
| OP-05 | Save/Close/Open preserves the full document and settings with a new runtime identity and clean file. | Same native lifecycle; [separate native SVG/Cut restart](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/project-restart-20261018/README.md) also proves clean process exit and native reopen with unchanged document/settings/file. Crash recovery and session-only state remain outside this evidence. |
| OP-06 | Real attached MCP sees native edits, refuses stale mutation, applies one guarded edit to the live document, and observes native Undo. | [Live adapter and contention evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/process-mode-contention-20261018/README.md). |
| OP-07 | Received Birch cutting geometry/settings match an independent expected result. | [Birch complete-job check](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/birch-transfer-20261018/README.md) passes recipe provenance, geometry, emitted settings and exact setup/tail bytes under the native journey's captured neutral profile. Recommended accessory policy is separate under OP-10. |
| OP-08 | Matching-state pinned Studio comparison, larger viewport and complete keyboard/dialog behavior. | Open for this complete ordinary journey; earlier individual-view checks retain only their original scope. |
| OP-09 | Hover guidance from a removed page or replaced document cannot appear as guidance in the editor. | `hover_hint_lifetime_follows_page_and_document`, retained-image positive/negative observer, and [native recovery evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/hover-hint-lifetime-20261018/README.md). |
| OP-10 | Ordinary accessory policy follows characterized Recommended settings while retaining explicit overrides and invalidating stale candidates. | Partial. [Shared policy integration](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/accessory-policy-20261018/README.md) preserves policy identity, recomputes material defaults and retains explicit overrides with candidate invalidation. Ordinary UI still defaults to neutral; faithful per-accessory/default adoption and native acceptance remain open. Settings writes alone grant no Process policy authority. |

No simulator acceptance establishes physical cutting quality or authorizes a
hardware operation. All pending requirements remain part of the active goal.
