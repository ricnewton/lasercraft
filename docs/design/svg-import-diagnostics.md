# SVG import diagnostics

Ordinary SVG import reports the first failure reached by the shared parser.
It rejects the complete import before changing the document, selection or
history. The same controller message is used by the native UI, CLI and MCP.
The historical rectangle action and generic parser APIs retain their original
error categories and messages.

`parse_svg_design_detailed_with_profile` supplies an optional typed reason,
recognized element and zero-based byte offset of its opening tag. It runs the
same parser once. Reasons are attached at actual rejection branches; a second
inspection pass cannot substitute a guess for the parser's failure.

Known unsupported elements, attributes, inline properties and elliptical-arc
commands can receive specific labels. Content inside definitions has its own
reason. Labels come from closed enums; unknown names receive a generic label.
The report never copies source values, IDs, text, file paths or namespace URIs.
Location is omitted unless it corresponds to a successfully read opening tag.
It is not a character, line, attribute or path-command position.

Invalid input and resource-limit failures keep their generic messages. A
malformed transform can fail before an unsupported element is dispatched, and
the path tokenizer can reject a malformed number before command dispatch.
Reports preserve this validation order. They do not collect every possible
issue, silently discard artwork, or promise that converting a feature preserves
its appearance or processing geometry.

Verification covers accepted-candidate equality with the generic APIs, exact
reason/location cases, privacy sentinels, validation precedence, namespaces,
metadata and failed-import atomicity. These are offline import claims; they do
not establish device acceptance or a completed cut.

Implementation: `app/src/svg_import.rs` defines the typed report; the shared
Controller calls the detailed parser for ordinary design import. The legacy
rectangle parser remains unchanged. `app/tests/svg_diagnostics.rs` covers the
reporting contract with original fixtures. Some helper failures, including
unsupported fill/stroke values, dimensions and transforms, still use the generic
category; the report makes no inferred cause claim for them.
