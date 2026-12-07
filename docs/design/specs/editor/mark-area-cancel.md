# Unfinished Mark area cancellation

An unfinished marking draft must not erase committed areas or artwork. The
warning text and Yes label are observed in [pinned Studio evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-marking-trial-02/actual-README.md).
That reference trial did not complete Yes; terminal Studio behavior remains
unqualified. The preservation and reservation rules below are Lasercraft's
existing shared-controller contract, to be exercised through the native dialog.

| Requirement | Native acceptance |
| --- | --- |
| MC-01 | With a committed region and imported artwork, reopen marking and capture one temporary point; Cancel displays the exact warning plus No and Yes. |
| MC-02 | No returns to the same draft ID, point list and active reservation, preserving committed regions and the complete document. |
| MC-03 | Escape from the confirmation returns to capture with the same preservation guarantees. |
| MC-04 | Cancel then Yes clears the draft only after terminal cancellation, preserves committed regions and artwork, and sends exactly one vendor exit. |
| MC-05 | A subsequent native reopen succeeds, proving reservation release. Confirmation clicks do not activate underlying Framing or Process. |
| MC-06 | Controls remain visible and reachable by pointer and keyboard at 1100×740 and a larger recorded viewport. |
| MC-07 | Cancel closes an unchanged reopened guide without asking to discard committed regions. Staged guide edits still require confirmation; No/Escape return to the guide and retain those edits. |

Current status: MC-01–06 and MC-07's unchanged-guide close pass in the
[native two-viewport run](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/mark-area-cancel-20261018/README.md).
MC-07's staged guide edits and phase-aware confirmation return have unit
coverage; native acceptance of those branches remains outstanding. Existing
[continuity evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/mark-area-continuity-20261017/README.md)
establishes adapter cancellation and a different native completion/reopen journey;
it is not proof of this confirmation flow. The new run uses the Rust private runner,
standalone simulator and actual input. Preserve screenshots, status observations,
wire exit count, fixture/binary identity and cleanup receipts. No physical device
operation is part of this contract.
