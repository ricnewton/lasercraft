# Vector SVG export

Export SVG writes all current vector artwork through the shared Session owner,
the same export_svg_file action used by CLI and MCP. GPUI uses the existing async
destination chooser with Untitled.svg and frozen document identity/revision.
Pending process/planning/text edits block export before the chooser and again on
return. Cancel writes nothing; stale source is refused by the owner. Export does
not mark the project saved, change its path, source, history or revision.

The existing serializer retains canonical millimetre root dimensions and vector
geometry. Text becomes filled outline paths; bitmap content refuses. Processing,
planning, groups and editable font identity are not SVG project persistence.
Use Save As for a Lasercraft project. Selected-only export and richer image
formats remain separate parity work.

The scoped native/adapter checkpoint is
[`studio-discovery/native-svg-export-20261011`](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/studio-discovery/native-svg-export-20261011).
