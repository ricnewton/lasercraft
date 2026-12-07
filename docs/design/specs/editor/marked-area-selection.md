# Artwork selection inside marked areas

Mark area describes a work region. It must not prevent editing artwork within
that region. This contract covers the GPUI editor and independent simulator;
it makes no claim about physical machine results.

| Requirement | Observable acceptance | Evidence |
| --- | --- | --- |
| MA-01 | Completing Mark area returns to the editor without activating controls behind the dialog. | Native journey completes marking, then uses the Import rail. |
| MA-02 | An actual artwork hit takes precedence over a marked-area overlay. | Native imported group can be selected within a rectangle; focused unit test checks multiple zoom scales. |
| MA-03 | Dragging a selected group translates every member equally, preserving geometry, membership and settings. | Native journey checks both retained path transforms and the rest of the document. |
| MA-04 | Undo restores the document exactly. | Native journey compares complete documents. |
| MA-05 | Ctrl and Ctrl+Shift preserve deep selection and toggle semantics inside an area. | Focused GPUI state test and native deep selection/add/toggle journey. |
| MA-06 | Clicking unused area space selects the area; deleting it preserves artwork. Circles use their ring rather than stealing their interior. | Native rectangle selection/deletion with exact artwork comparison; circle hit tests. |
| MA-07 | Invalid pending text edits keep focus and prevent conflicting selection changes. | [Native marked-text recovery](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/marked-text-recovery-20261018/README.md): empty draft blocks artwork selection, typing without refocusing recovers, exact Undo restores artwork. |

Engine-harness marking tests and the in-process UI tests in `src/ui_tests.rs`
(Mark area panel, dragging a selection by its blank space) cover these
requirements in `cargo test`; the nightly `canvas-selection` smoke journey
checks real pointer and modifier input on the canvas.
