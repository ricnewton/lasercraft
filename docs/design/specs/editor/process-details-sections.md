# Process details navigation

Replace the mixed preparation/viewer/diagnostics scroll with three explicit
sections. This is a Lasercraft usability correction using the pinned Studio
Device settings navigation pattern, not a claim that Studio has this dialog or
these section names. Reference: [`simulator-device-info-settings-20261018/studio-loaded-device-settings.png`](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-device-info-settings-20261018/studio-loaded-device-settings.png);
Studio1.9.11/M1 Ultra1.9.36. The existing Device settings renderer supplies the
164px navigation, selected-row treatment, divider and independently scrolling
content pattern.

Use the title **Process details**, a viewport-bounded880×700 maximum panel,
164px navigation and persistent guarded **Back to editor** footer. Preview width
must fit the available content. At1100×740 and1400×860 the header, sections and
Back remain reachable while content scrolls.

| Section | Contents |
| --- | --- |
| Preparation | Distance and provenance, connection/profile actions, preparation mode, material, explicit placement and X/Y inputs, retained placement acquisition/acknowledgements, ordering and Prepare candidate locally. Existing editable accessory presets stay in a labelled Advanced setup group. |
| Prepared job | Plain-language candidate summary, artwork/path preview and playback controls, review/upload, mandatory physical review/runtime/arming controls, attempt status and cancellation. Empty state explains absence of a candidate. |
| Technical details | Candidate/document IDs, revisions/epochs, hashes/sizes, raw context, provenance pages, detailed placement observations, contour ordering and machine-program pagination. |

Sidebar Details opens Preparation. Process/Processing Details opens Prepared job.
Section changes affect presentation only: preserve drafts, selection, candidate,
review status, playback and attempts. They never prepare, upload, cancel or change
accessory policy. Back/Escape retain the existing guarded viewer-Pause dismissal.
Mandatory review controls remain visible in their workflow section.

Keyboard traversal includes section selectors, applicable visible numeric inputs
and Back. Enter/Space activates a section once. Moving sections must not leave
focus on a hidden input; focus reveal scrolls only the current content. Existing
modal isolation and key bindings remain intact. Full keyboard conversion of every
legacy text command is a separate requirement, not implied by this slice.

Acceptance uses genuine private GPUI input at both sizes: navigation, focus,
invalid Distance/offset recovery, scrolling, background isolation, and reopen.
A genuine prepared candidate must expose preview/review without hashes or raw
Rust representations above it; Technical details must retain those observations.
The connected placement recovery and full Process/upload/simulatorStart/completion
journey must continue to work. Play followed by Back and Escape must still pause
the same preview before editor return. Observe the live document and real CLI/MCP;
never seed through APIs the actions claimed as native.
