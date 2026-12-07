# JOB-009: shared offline preparation and file export

Superseded by the [approved implementation contract](../approved/JOB-009-shared-job-preparation-export.md).

Draft implementation contract, 10 October 2026. Builds on approved [JOB-008 assembly](../approved/JOB-008-planar-job-assembly.md) and [JOB-007 archive](../approved/JOB-007-single-laser-task-archive.md). Root and Astra agreed the interface below. No new Studio-style GUI widgets are implied: the immediate GUI integration is through the existing GUI-owned controller/session, also used by attached CLI/MCP. Reference preparation/export entrypoints are being researched separately.

## Controller and action interfaces

Add the pure shared controller method:

```rust
pub fn prepare_job(
    &self,
    context: crate::job::PlanarJobContext,
) -> Result<crate::job::PreparedPlanarJob, String>;
```

Reject unfinished Vector editing before calling the existing document-derived builder. No document, saved path, dirty flag, selection, history, simulation or revision changes. Do not accept externally prepared G-code or archive bytes. Reuse the current strict context types, requiring explicit profile, material category and translation.

Two automation actions share this method and the same summary construction:

```json
{"action":"prepare_job","arguments":{"context":{...}}}
{"action":"export_job_file","arguments":{"context":{...},"format":"gcode","path":"/chosen/output.gcode"}}
```

`format` is exactly `gcode` or `task_archive`; archive extension is not used to infer format. Reject unknown arguments, missing/null context, unknown format/profile/category and invalid translation. Path must be a nonempty string of at most 4096 UTF-8 bytes (an explicit local API policy, not an OS guarantee).

`prepare_job` returns `{"summary": SUMMARY}`. `export_job_file` returns `{"summary": SUMMARY,"file":{"path":STRING,"format":FORMAT,"bytes":INTEGER,"sha256":STRING}}` only after the atomic write succeeds. Summary is:

```text
context                  exact accepted PlanarJobContext
object_count             number of compiled objects
object_pass_count        sum of each object's retained passes, not archive cycles
processing_length_mm     existing total_processing_length_mm
ordering                 "document_order"
repeat_order             "object_contiguous_same_direction"
max_curve_deviation_mm   maximum reported curve bound, or null if no curves
gcode_bytes              exact UTF-8 byte count
gcode_sha256             lowercase 64-hex digest of exact prepared bytes
machine_sequence_verified false
device_acceptance_verified false
```

The `gcode_` fields describe prepared job text even when exported format is ZIP; `file.sha256` and `file.bytes` describe the actual written artifact. Archive `cycle_num` remains one. The summary contains no per-object source geometry, raw job text, processing-preview strings, ZIP bytes or base64. Its size stays small at all supported document limits; assert a 16 KiB encoded summary cap defensively. No existing IPC limit is increased.

There is no prepared-artifact cache, token or required prior preparation call. Export may be invoked directly with an explicit context. The summary hash is reproducibility evidence, not a permission gate. For a UI that later presents preparation before export, retain the exact context and document identity/revision with the displayed summary; any subsequent edit invalidates that presentation.

## Attached session and file effects

Both actions require current `expected_document_id` and `expected_revision` when attached, exactly like the existing guarded previews and exports. Check before preparation or file work under the same session lock as the action. Metadata before and after success or failure is unchanged. Standalone CLI/MCP uses the same controller/action implementation without inventing an attached document identity.

Preparation is a guarded read; export is a filesystem effect despite being document-read-only. MCP marks preparation read-only/idempotent, and export non-read-only with replacement semantics clearly described. Add both names wherever attached precondition keys are recognized/stripped; do not broaden stripping for unrelated tools. `discard_document_id` is not accepted for either operation.

For `gcode`, write the prepared UTF-8 text. For `task_archive`, call the fixed single-task packager with those bytes. Complete compilation/packaging and summary validation **before** creating any output file; reuse `io::write_atomic` for complete write, fsync and atomic replacement. This preserves the existing explicit-path export policy, including replacing an existing target. Do not modify `saved_json` or the editable document path. Report a file error after failure and preserve the prior target where the atomic helper guarantees it; no success-shaped partial result.

Use existing preparation16 MiB/archive17 MiB caps and stricter compiler/document limits. Input remains at most2.1 MB per JSON line; attached reply remains at most4.2 MB. MCP duplicates results into text and structured content, which is another reason to return only a bounded summary. File hashes cover exact bytes passed to the atomic writer. Do not add task uploads, device/profile loading, connection requirements, automatic retries, deferred writes, hidden saves or cutter calls. Existing synchronous session serialization is sufficient for this bounded first packet; it introduces no stale asynchronous completion path.

## Ownership and acceptance

- Sol: controller method, strict automation argument types/dispatch/summary, focused standalone tests. Add no job compiler or ZIP formatting changes unless review finds a defect.
- Root: session guard lists/local methods, MCP schemas/annotations, attached real-process CLI/MCP tests and documentation. No new reference-looking GUI controls before the reference entrypoint is characterized.
- Astra: independent review of guards, resource boundaries and side effects.

Required tests:

1. GUI-owned mixed geometry/settings document prepared through attached CLI and MCP yields identical summaries; its document/revision/dirty/path/history/selection remain unchanged. Use the real existing session process rather than a separate in-memory surrogate.
2. Both formats export exact bytes reproducible from the pure builders. Independently read ZIP entries/CRC/descriptor; archive passes remain task cycle1. Verify reported file digest/size and false qualification flags.
3. Stale document identity and stale revision reject before any file creation/replacement. Changing only context changes the prepared output as applicable; explicit zero translation has no hidden29 offset.
4. Unfinished Vector, invalid context/format/path/unknown fields and build failure preserve state and any preexisting target. Filesystem failure returns an error without marking the document saved.
5. Existing target replacement follows the atomic helper. Summary stays under16 KiB for large supported documents; no full G-code/ZIP/preview is returned through CLI/MCP.
6. Repeating preparation is deterministic. Direct export without a previous preparation call works. Calls need no device configuration or connection, and ordinary tests cannot contact hardware.

After this packet the app can prepare/export its supported offline workflow through its shared GUI session and automation interfaces. It still does not claim Studio's complete job optimizer, live setup accuracy, UI export parity or device execution qualification.
