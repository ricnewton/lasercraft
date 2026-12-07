# Passive Mark Area recovery

This local recovery path supports handing recovered artwork and committed Mark
Area geometry to an updated application while the old window remains open for
its unsaved state and undo history. It is not full session migration, live device
reconnection, or a change to the project file format.

The geometry model and attached shared-session action are implemented. Independent
CLI/MCP adapter and native recovery acceptance remain separate work. Do not close
the old application based on model or shared-session tests.

## Model contract

`RecoveryGeometry` version1 contains regions with a source ID, shape, points and
selection flag. Unknown fields refuse. It cannot carry a projection, draft,
connection epoch, owner token, pending operation, approval or measurement.

The initial scope is nondegenerate Rectangle and Line, each with exactly two
finite one-decimal coordinates in the existing Mark Area coordinate range.
Circle, Polygon and degenerate paths explicitly refuse; this is narrower than
all descriptors the vendor workflow can retain. There must be1–256 regions,
unique bounded IDs and at most one selection. Original points are retained
exactly; projection is constructed internally through existing validation.

Recovery only installs into an empty store without a draft and with both expected
marking and overlay revisions matching. All validation and ID allocation precede
mutation. Checked revision increments refuse overflow. Each region gets a fresh
ID distinct from every source and destination ID; a receipt records the mapping.
An occupied destination refuses a repeated import. It never merges or replaces
existing overlays.

## Shared-session integration

Load the recovered authored document first. Under the session lock, require the
explicit destination session/document identity, document revision, canonical
authored JSON SHA-256, and both Mark Area revisions. Bound serialized input before
parsing and refuse unfinished edits or active operations. Require an offline,
disconnected **fresh** destination with admission serialized against connection changes.
No transport call, candidate, connection, measurement or approval may be created.

`mark_area_recover` is attached-only. The request requires `expected_document_id`
and `expected_revision`, and refuses `discard_document_id`. Its strict arguments
are `geometry`, `expected_session_id`, `expected_document_sha256`,
`expected_marking_revision`, and `expected_overlay_revision`. The hash is lowercase
SHA-256 of current `Controller::json()` / `Document::to_json()` canonical authored
bytes, not arbitrary formatting of an input file. Serialized arguments are bounded
to256KiB before typed parsing. Success returns `mappings` (source/destination IDs),
`marking_revision`, and `overlay_revision`.

Admission holds the Session lock, then obtains the device lock with `try_lock`
and retains both through local publication. Only Unconfigured or Disconnected is
admitted, with no pending operation, owner, retirement, closing controller,
upload/frame attempt or operation control. Retained terminal upload/frame receipts
also refuse in this first fresh-destination scope. Refusal changes nothing; it does
not clear old receipts or weaken normal operation guards. The convenience Session
action uses the same guarded route; standalone automation has no fallback.
Fresh also means this device controller has never allocated an instruction owner
(`next_owner_token == 0`). A retired owner can have released the device lock before
its Session cleanup callback runs; rejecting previously owned controllers prevents
that delayed callback from clearing newly recovered overlays. The callback never
runs with the device lock held.

Preserve the original capture separately. Bind it to the authored recovery only
when source session/document/revision provenance agrees; otherwise label it as a
recorded snapshot. Do not promote draft regions to committed overlays. Keep the
source window open when it is still running; its binary cannot export history.
The 18 October desktop session check confirmed the original session still live;
an earlier sandbox-limited process check could not see it. A fresh coherent
snapshot contained unchanged authored content but no committed overlays. Handover
therefore opened that current document in the verified build without restoring
the older rectangle. The original window and its undo history remain untouched.

Recovered geometry has the same lifetime as ordinary passive Mark Area: authored
document replacement and device-owner retirement clear it. Initial handover stays
disconnected. This is not persistent marking across device changes.

## Acceptance

| ID | Requirement | Evidence/status |
| --- | --- | --- |
| PR-01 | Rectangle/Line coordinates and selection survive; projections are internal. | Model tests, including exact decimal rectangle regression. |
| PR-02 | Invalid fields/geometry/IDs/selection, active draft, occupied destination, stale and overflowing revisions refuse atomically. | Model tests. |
| PR-03 | Old source IDs cannot address recovered overlays; returned new IDs work with fresh revisions. | Model test. |
| PR-04 | Destination session/document/hash/CAS and input bounds are enforced atomically. | Five shared guard tests and three real CLI/MCP adapter tests pass. |
| PR-05 | Authored document, undo, saved/dirty metadata and device/candidate authority remain unchanged by overlay import. | Shared-session preservation test and private native recovery-03 pass. |
| PR-06 | Real private GPUI input selects and moves artwork inside the restored visible overlay; wrong imports preserve state. | Private native recovery-03 passes with an explicit synthetic rectangle, independent simulator idle and app offline. |
| PR-07 | Owner handover preserves the source capture and any still-running source window, with recovery scope clearly identified. | Fresh document opened in verified build; original session preserved. Current source has no overlays, so older geometry was not reintroduced. |

Six focused model tests and fourteen existing Mark Area store tests passed on
18 October2026. Strict workspace all-target/all-feature Clippy and formatting
are required before integration; these do not substitute for pending adapter or
native acceptance.
