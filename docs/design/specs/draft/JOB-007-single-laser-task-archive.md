# JOB-007: independent offline single-laser task archive

Superseded by the [approved implementation contract](../approved/JOB-007-single-laser-task-archive.md). This draft is retained as planning history.

Draft, 10 October 2026. Based on the installed-code archive trace; the isolated descriptor oracle now passes, and independent review found no blocker. Implementation and actual ZIP verification remain pending. This packet defines an offline packaging component, not a complete prepared machine job or a transmission operation. Existing processing motion bodies lack complete setup/tail semantics and must not automatically become qualified machine jobs merely because ZIP packaging exists.

## Input and output boundary

The first builder takes an owned byte slice representing one already-prepared laser task. It does not accept filesystem paths, arbitrary archive entry names, opaque vendor archive bytes or live connection state. The task filename is the characterized single-task name `1-laser_gcode.txt`. Empty or oversized input returns a typed error before archive allocation. Use an explicit implementation resource cap (initial proposal 16 MiB task bytes), not a purported cutter capacity.

Return an in-memory ZIP plus a structured description and explicit `machine_sequence_verified: false`/`device_acceptance_verified: false` metadata. A successful archive build proves serialization only. No GUI Process enablement, network operation, file-channel connection or automatic save is part of this module. Shared-controller exposure follows a characterized job-preparation workflow after the complete job context is established.

## Description semantics to verify

The pinned static trace identifies root `task_total: 1`, `task_list: ["t_0"]`, and `t_0: { cycle_num: 1, tool_type: "Laser", file_name: "1-laser_gcode.txt" }`. `cycle_num` describes the task-level loop, not per-object passes. The description must not multiply or reinterpret passes already emitted by processing. Two ZIP entries are expected: the named task and UTF-8 `describe.json`. The desktop writer flattens basenames and enqueues the task first, description last. It uses zlib level 4; actual ZIP record order and filesystem-derived metadata remain unobserved. Description is compact JSON.

ZIP metadata must be an explicit local policy where reference bytes are not invariant. Use an established ZIP library and bounded in-memory writing; do not write a bespoke ZIP encoder just to avoid adding a dependency. Use deflate level 4 to match the characterized writer setting, fixed timestamps as an explicit local determinism policy, and task-then-description entry order. Record that Studio does not fix timestamps and that these choices do not establish identical compressed bytes or metadata. No claim of byte-identical archives without evidence about timestamps, compression and entry ordering.

## Acceptance

- Independently inspect emitted ZIP entries with a second reader (e.g. Python standard-library `zipfile`), checking CRC integrity, exact names, decompressed task bytes and parsed description.
- Unit tests cover exact one-task description, task-level cycle independent of supplied motion content, empty/oversized input and deterministic local metadata policy.
- Reject unsupported tools/tasks by construction; no generic multi-tool task list in this first API.
- Verify the output contains no absolute paths, parent traversal, duplicate names or unreferenced entries. Fixed internal filenames make these input classes unrepresentable.
- Assert resource limits and no filesystem/network effects; archive success must not set either verification flag to true.
- Preserve static provenance and any remaining gap between the original packager and Studio's local archive helper. Hardware acceptance is a separate future observation.

The finalized archive trace, isolated descriptor oracle and independent review establish the schema/pass semantics. Before implementation acceptance, verify the original ZIP builder with the independent reader and retain its explicit local metadata policy; do not promote packaging success to complete machine-job verification.
