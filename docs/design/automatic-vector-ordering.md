# Explicit automatic polygon ordering

The reliability campaign adds a separate pure planner in
`automatic_vector_ordering`. It does not replace the source-derived native raster
planner, change saved priorities, or confer device authority. Session and adapter integration are separate qualification steps.

Inputs declare closed polygons with an implicit last-to-first edge, integer
micrometre coordinates and an explicit start point in that same domain. The
planner rejects open/curved geometry, unsupported operations, boundary contacts,
self-intersections and degenerate polygons. It checks exact integer segment
predicates before winding containment; bounding boxes never establish nesting.
Source-to-renderer-grid equivalence is the caller's separate obligation.

All Score contours precede Cut contours. Each enclosed Cut must finish before its
enclosing Cut becomes eligible. Among eligible contours, squared distance to an
existing vertex determines the next visit; input encounter order then vertex
index break ties. Traversal preserves forward winding and returns to that entry
vertex. Each contour's declared passes must remain contiguous in the eventual
renderer. This is a deterministic greedy heuristic, not a global optimum or a
cooling strategy.

A plan retains the exact source/contour identities, settings fingerprints,
passes, visits, dependencies and a versioned input fingerprint. Its fields are
private with read-only accessors. Hashing an opaque caller binding does not prove
its freshness or grant motion authority.

Limits are 256 contours, 4096 total vertices, coordinates within ±1,000,000,000 µm,
1–10 passes, and four million segment comparisons. Eligibility uses prerequisite
counts and reverse adjacency: each dependency is released once. An independent
review found that the initial repeated dependency scans could examine roughly
538 million entries for an accepted 256-contour nested case. The retained
maximum-size regression proves exact inner-to-outer order and 32,640 releases.

Root verification passed 12 planner tests and strict workspace checks. This is
partial progress on REL-026; explicit user selection and independent/native
journeys remain separate gates. Evidence:
[planner integration](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/engine-reliability-20261025/automatic-ordering-core-main-report.json).

The explicit `automatic_vector_mapping::prepare` backend qualifies output-enabled
closed Rectangle/Path leaves against the existing renderer grid. It rejects any
coordinate changed by quantization and checks authored closure before transforms.
The source/context/start binding and original leaf identities survive mapping to
ordered execution runs. Existing serialization keeps every contour’s passes
contiguous. Eight root tests inspect actual G-code and playback; 20 existing
vector-planning tests and strict workspace checks pass. This backend alone does
not provide a saved Auto policy, Session freshness or observed-head authority.
Curves, open paths and mixed unsupported output refuse without fallback.
[Mapping evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/engine-reliability-20261025/automatic-mapping-main-report.json).

Saved `AutoContainedNearby` is now an explicit document edit with Undo/Redo.
The shared ordinary Process selection requires a transient `offline_emitted`
start in bounded integer micrometres. Project reopen retains the ordering policy
but never restores routing-start or observed-position authority. Public compiler
and job entries that lack this start refuse Auto; they cannot emit a legacy order.

Named CLI Process routes and the MCP schemas expose this guarded selection.
Candidate receipts bind the exact planner/mapping versions, source, selection and
start. REL048 found that the existing freshness predicate rejected every new Auto
receipt after successful preparation. Its repaired policy-specific comparison is
used by upload admission and estimate status/publication. Root verification covers
nine policy tests and59 real CLI/MCP subprocess calls, including a Ready estimate
for the same candidate and the intended offline upload refusal. Native selection
and observed-head acquisition remain separate unfinished gates.
[Policy and adapter evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/engine-reliability-20261025/automatic-policy-adapters-main-report.json).
