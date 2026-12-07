# Copy and paste processing settings

Implemented; native editing, persistence and simulator-received Process output
verified, 17 October 2026. The ordinary editor workflow copies
processing settings inside the running application, independently of artwork/text
and the OS clipboard. [Original execution](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/processing-clipboard-source-20261017/README.md)
qualifies the active graph, mode switching, Output, inactive retention and history.
This is not a foreign Studio graph import format or complete clipboard parity.

## Shared state and lifetime

One service owns a cloned supported payload and a monotonically changing generation,
above parked/new/opened document controllers. Its lifetime is the application or
standalone adapter process; restart begins empty. New/Open/project switch/source
close, Paste, Undo and failure do not erase the buffer. No payload is project JSON.
Copy never changes geometry, selection, document revision, dirty state or history.
Successful Copy replaces the buffer; invalid/empty Copy retains the prior generation.

The payload includes active Score/Cut operation, complete RetainedProfile including
all Custom/SoftwareDefault/OfficialRecipe origin data, primary Output
and explicit software-family/flat-mode/material compatibility. Clone every retained
RecipeProvenance field and excluded-projection metadata. Do not copy source inactive
profiles, source IDs/geometry/selection, Distance, connection or canvas defaults.
No catalogue fetch, hash regeneration, or conversion to Custom is needed to clone
already validated local data. Arbitrary vendor graph/modifier states remain outside
the current model and are not silently reduced to numeric settings.

## Compatibility and atomic paste

Map the existing primary material choice to its numeric MaterialIdentity.id, with
Unknown represented by0; family and flat-mode also match. Do not compare names,
thickness, catalogue hashes/recommendations, source document IDs or recipe origin
as material identity. No extra laser-power comparison is inferred from vendor logs.
This is the current typed-model projection, not arbitrary object-material equality.

Normalize targets and validate current document/revision/selection before capture
or paste. Multi-source Copy initially requires identical full active profile/origin,
operation and Output. This is an explicit conservative capability limit: original
legacy equivalence grouping has not been executed, so never sample a mixed first
source and claim matching admission. Fill/bitmap/composite/multidevice source states
remain unsupported; ordinary vector destinations may change from Fill to Score/Cut
while retaining that Fill profile. Unsupported destination kinds are skipped with
explicit reasons. Invalid/missing IDs and stale requests refuse atomically.

Paste requires the expected clipboard generation. Clone one complete candidate;
for each eligible leaf replace only the copied operation's whole profile, activate
that operation and copy Output. Preserve all other profiles, geometry, grouping,
planning keys, material context and unrelated output flags. Validate before one
publication. Report complete/partial status, applied IDs, skipped IDs/reasons and
whether document data changed. Zero eligible destinations causes no edit.

One Paste makes one history entry, including equal effective data. Its revision
must invalidate stale intents even where the retained document bytes are equal.
Undo/Redo restores profiles/mode/Output together and selects eligible IDs, matching
the executed source history. Stronger local validation rollback is not a claim about
original general failure rollback.

## Interfaces and native interaction

GUI/CLI/MCP share copy_processing_settings, paste_processing_settings and read-only
processing_clipboard_status. Requests carry existing document/revision and optional
selection-epoch guards; Paste additionally requires expected_clipboard_generation.
Status returns available,generation and optional operation. No raw graph injection
or separate adapter implementation. Standalone process lifetime is explicit.

Native uses nonblocking Session admission, Ctrl+Alt+C/V and ordinary Copy settings /
Paste settings menu entries. Text/numeric fields keep their own input behavior;
modals, file choosers, drawing and unresolved drafts block editor shortcuts. Fetch
fresh status before Paste and guard its captured generation; queued/busy work never
retargets a replacement document. Empty Paste is unavailable, Copy acknowledges,
and partial Paste reports its count/reasons without a diagnostic modal.

## Delivery proof

Core and real adapter tests cover all retained origins, deep-clone isolation,
source mutation/deletion/close, mode changes, inactive/Output retention, partial
eligibility, mismatch/empty/stale/generation refusals, equal-value history and
Undo/Redo selection, cross-document lifetime and serialization without the buffer.
Formatting/strict Clippy/build are required after writers freeze. Private GPUI
pointer/keyboard proof includes menus/shortcuts, focus/draft guards, two sizes,
document switch, Undo/Redo, native Save and fresh load. Simulated Process must use
the pasted active profile/Output; explicitly re-enable a copied Output-off object
before including it in the trial. Inspect actual received job independently.

All software acceptance is simulator-only on a private display. Original rendered
menu wording/gesture comparison, legacy grouping equality, unrestricted provenance/
modifier graphs, multidevice/composites and physical results remain separate gaps.

## Current verification

[Private native evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/processing-clipboard-20261017/README.md)
qualifies shortcuts, both menus, Undo/Redo, equal-value history, numeric focus
guards, native document switch/Save and fresh-process Open at two sizes. Full
workspace, strict Clippy and build pass. [Simulated received-output qualification](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/processing-clipboard-process-20261017/README.md)
now passes: actual saved Open, native Output-on, ordinary Process, independent
8-edge/two-pass/S30/F1200/Z10 archive check and task-bound completion. This closes
the bounded delivery contract, with the original-rendered, unrestricted graph
and physical limitations above retained.

The maintained native journeys are now Rust. The
[18 October editing and cold-open run](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/processing-clipboard-rust-20261018/README.md)
and [fresh Process run](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/clipboard-process-rust-20261018/README.md)
requalify the bounded workflow on the current recorded GPUI build, including the
explicit version19→20 fixture migration and fixed Details footer. Named gates
are in [native acceptance](specs/editor/processing-clipboard-acceptance.md).
