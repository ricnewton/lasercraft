# Canvas display units

Application preferences expose `display_units`, either `mm` or `in`, separately
from the SVG pixel import profile. Canonical document coordinates and generated
motion remain millimetres. Read-only length formatting uses exact division by
25.4 for inches, with two decimal places for mm and three for in; it never
writes formatted values back to geometry.

The shared Session owner accepts `set_display_units` with a strict
`{"display_units":"in"}` or `{"display_units":"mm"}` argument. Attached CLI and
MCP call that owner; standalone document controllers do not own application
preferences. Preference actions reject document identity/revision/discard
arguments and do not change document revision, history or prepared candidates.
They do not reinterpret device distances, text placement, SVG import units or
other fields explicitly labelled in mm.

The existing preferences file now writes strict schema 2 with both display
units and SVG import profile. Strict schema 1 loads as mm while retaining the
old profile and original file bytes. Loading never rewrites migration or invalid
storage. Invalid, oversized or unsupported data produces a diagnostic and safe
Studio72/mm defaults. An actual change writes both accepted fields atomically
before publishing either; each setter preserves the other field, no-op avoids
a write, and failure preserves accepted values and existing data.

The retained pre-change rectangle has X25.4/Y50.8/W50.8/H25.4 mm and therefore
X1/Y2/W2/H1 in. Core tests repeat switching while preserving exact source,
history, pending text and candidate association; they also preserve the literal
623-byte pre-change program. Native selector/readout qualification is recorded
separately when completed. Ruler, pointer, gesture and inch-editing parity remain
distinct work.

GPUI consumes accepted preferences through its existing polling path, including
preference-only changes without a document revision. The Canvas selector writes
through the shared owner asynchronously; it publishes no optimistic unit state.
Selected outline X/Y/W/H and bed extents follow the accepted display unit, while
resize buttons explicitly retain ±1mm. The native checkpoint under
[`studio-discovery/display-units-native-20261011`](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/studio-discovery/display-units-native-20261011) covers two
private window sizes, a retained pending Power draft, attached adapters,
restart persistence and a controlled storage error. Full native tests also
preserve selected object, pan/zoom, pending text/planning and upload association.
