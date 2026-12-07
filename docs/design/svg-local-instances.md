# Local SVG instances

17 October 2026. Implementation contract; acceptance is not yet complete.

Ordinary SVG import must render local `<use>` instances of existing admitted
outline geometry and groups, while `<defs>` contributes no artwork. This extends
the shared import controller used by GPUI, CLI and MCP. It does not alter the
legacy rectangle-only importer or introduce external resource loading.

## Parsing and instantiation

Use the existing quick-xml namespace-aware parser to build a bounded indexed
node arena and document-wide ID lookup. Preserve source offsets, element order,
strict XML/metadata checks and existing geometry/presentation helpers. Two-phase
parse and instance traversal supports forward references without XML serialization
or namespace reconstruction. Reject ambiguous duplicate IDs.

Walk visible children in document order. Expand each use at its own source
position; allocate independent candidate group memberships for each instance.
Referencing an ordinary visible element does not prevent that element's ordinary
rendering. Definitions have no independent rendered ancestry. Compose transforms
as parent × use-local × translate(x,y) × target-local; root viewBox/unit conversion
occurs once at the established leaf mapping boundary.

Use actual XLink namespace identity, with unqualified href || xlink:href precedence.
Decode once using JavaScript decodeURI semantics, preserving reserved escapes.
Only nonempty same-document fragments are admitted. Malformed escapes/UTF-8,
missing targets, external resources, xml:base, scripts/CSS, symbols, nested viewport
semantics and unsupported use attributes refuse the import without side effects.

Preserve input/element/geometry/sample/transform/depth limits and add bounded
expansion visits/reference depth. Detect active-ancestor cycles while allowing
repeated sibling references. Unused definitions still require strict admitted
content validation. Keep safe typed diagnostics: use-site reference failures and
original target offsets for malformed referenced geometry; no private IDs/URLs in
errors. Complete all parsing before controller mutation.

Presentation uses existing supported inheritance and explicit target properties.
The original-source witness can establish the paint inputs to original scene
embedding, but does not execute the later computed-style metadata conversion.
Definition-ancestor versus use-site final layer/process paint remains unqualified;
do not claim browser-computed-style equivalence from stubs.

## Proof

Parser cases cover forward/backward/visible references, renamed XLink prefixes,
primary/fallback href, Unicode/reserved escapes, independent repeated group
membership, exact leaf order and noncommuting transforms with independently
calculated coordinates. Refusal cases cover missing/duplicate/cyclic targets,
expansion bombs, excessive depth, unsupported late targets and malformed trailing
XML. Controller cases prove one aggregate placement/history operation, complete
Undo/Redo, serialization and no mutation/ID/placement consumption after refusal.

Real CLI/MCP processes must admit/refuse the same inputs. A private native chooser
journey must import instances, edit/group/process, save/reopen and Undo/Redo.
Actual generated output is checked independently against expected instance paths.
Matching disconnected Studio evidence remains separate from local acceptance.

## Reference and limits

Retained Studio core SHA256
19de30c93fee0e71757c424bf90b314e8b339ee208e92231a034260b4f98ef6f:
embedIntoNode UTF-8 bytes 1088846–1091772; cycle helper 1083671–1083736;
populateSceneRecursive 1092745–1095450. Source supports decoded local lookup,
ancestor-cycle detection and separate ordinary/merge transform paths. Existing
lab/studio-svg-hierarchy-reference.cjs supplies an already-populated scene and
cannot establish this DOM/use seam. New original-source witness explicitly records
its DOM/style/scene/matrix collaborators. Numeric admission caps and atomic refusal
are Lasercraft policies, not measured Studio limits. No physical trial is needed
for parser implementation, and no historical device approvals resume.
