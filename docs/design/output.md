# Retained processing Output

Output changes processing eligibility while retaining artwork, selection geometry, processing settings and editable Power/Speed. It uses the same typed controller for GPUI, CLI and MCP.

## Scope and storage

Documents require `output_scopes`. Each sparse entry contains a typed scope and sorted disabled leaf IDs. The only admitted scope is `{canvas:"primary",target:"project_primary",mode:"laser_plane"}`. Both supported planar preparation recipes use that logical project slot. It is not a serial number, connection identity, installed-head observation or profile-content hash. Changing connection state does not reassign Output. Unknown contexts are rejected rather than silently mapped to this slot. Additional canvases/devices/modes require an explicit contract and migration.

Empty Output state means enabled artwork. Missing state, duplicate/unknown scopes, invalid/duplicate/missing leaf references and unknown fields are rejected before adoption. No `output_enabled` flag is added to geometry. Turning every leaf on removes the sparse entry. Document/history snapshots and Save/Open retain eligibility; duplicate remaps disabled IDs to copied leaves and delete removes references.

## Controller and guards

`targets_output_state` accepts `scope` and shape/group `targets`, resolves and deduplicates leaf members, and returns `state` (`on`, `off`, `mixed`), `leaf_count` and `enabled_count`. Empty/invalid selections refuse. `set_targets_output` additionally accepts `enabled` and optional `expected_selection_epoch`. The full target set validates before mutation. A change is one history transaction; a no-op preserves revision/history. Attached mutations require existing document/revision guards. Actual CLI/MCP processes independently exercise these guards and share the live GUI document.

GPUI captures the observed document, revision, selection epoch, source generation and targets before activation. Pointer and focused unmodified Space/Enter use one guarded click route; On goes off, Off/Mixed goes on. A pending lock retry retains that intent and its two-second deadline, with cancellation/stale-source checks. It does not retarget newer selection or bypass controller admission. Mixed uses the pinned outlined-minus treatment; ordinary on/off uses the normal track.

## Processing

One shared `Document::output_shapes(scope)` predicate filters vector generation, raster eligibility/preflight/interleaving, legacy Score and derived job inputs. Whole-document and asset integrity validation remains separate. Candidates/summaries bind the Output scope. Metadata changes invalidate existing preview/estimate/preparation authority; Undo cannot revive an earlier candidate token.

Ordinary Process rejects zero eligible leaves before low-power Tips, after existing edit/Distance/source guards. Low-power warnings examine active settings of eligible leaves only. The refusal grants no preparation or device authority; later compilation still validates its captured source. RetainedPlacement context and connection guards remain in force. Manual explicit-selection Framing has not been broadened without its own reference contract.

## Qualification and limits

[Core regression](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/studio-discovery/studio-output-core-quality-01/README.md) and [native journey](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/studio-discovery/studio-output-native-01/README.md) qualify this scoped increment, including A-only processing exclusion, all-off refusal, native Save/Open/fresh restart and independently invoked live adapter/history actions. Earlier native keyboard evidence remains pinned separately. Group/duplicate and raster behavior have core tests; this increment does not claim their complete native journeys. Artwork clipboard, other processing contexts, inactive Studio-mode persistence, XS compatibility, framing and physical results remain separate work. All full-app inventories remain open.
