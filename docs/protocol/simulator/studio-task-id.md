# Studio caller task identity

Normal admitted upload configuration accepts exactly:

```json
{"method":"PUT","url":"/v1/processing/upload/config","params":{"gcodeType":"combine","fileType":"normal","operate":"normal","taskId":"01234567-89ab-4cde-8fab-0123456789ab"},"data":{}}
```

The same instruction owner must have completed a valid `tmp.gcode` transfer,
including all bytes, MD5 and archive checks. Configuration commits the supplied
ID only after every existing order/owner/field check succeeds. Extra fields,
invalid IDs, premature, duplicate and injected-refusal configurations cannot
replace it or change processing state. Frame configuration with taskId is refused.

The request sequence and identity preservation are source-derived. The original
Processing method creates `crypto.randomUUID()`, stores it and invokes upload;
the shared facade passes it through the identity params hook. The V2 sequential
executor resolves file transfer before issuing configuration with the three
default params plus taskId. The original getter returns the field without
coercion, and `isSameTaskIdWithDevice` uses strict equality. The reference probe
executes those original bodies; neither the implementation nor the probe imports
production Lasercraft codecs/state.

The parser rule is explicit **model policy**, not a firmware validator: exactly
36 ASCII characters in UUIDv4 form `8-4-4-4-12` hex groups, version digit `4`,
variant nibble `8`, `9`, `a` or `b`, case insensitive hex. Accepted spelling is
preserved exactly, including uppercase. Empty/oversized IDs, other versions,
wrong variants, whitespace and nonstrings are refused. This supports the normal
randomUUID path. Imported-job empty IDs and arbitrary caller labels are outside
this slice. No UUID normalization, generation or uniqueness database is added.

The existing no-taskId normal and frame contracts still produce `SIMULATOR-TASK`.
The task config getter, runtime `curMode.taskId`, operator snapshot `task_id`, and
emitted Studio status event `info.taskId` project the same configured transfer
value. The response to configuration itself remains `{}`. No event scheduling,
status transition or operator Start rule changes.

## Existing lifetime retained

| Existing model transition | Task identity |
| --- | --- |
| No transfer, negotiated/receiving/complete but unconfigured | Empty |
| Accepted configuration | Supplied ID, or legacy SIMULATOR-TASK |
| Prepared, Start, pause, resume, finish or Stop with configured transfer retained | Same exact ID |
| Transfer abort changes phase to aborted | Empty |
| Instruction owner retirement clears transfer | Empty, even when processing status remains prepared/finished |
| Reset | Empty, IDLE |
| New transfer/configuration after existing lifecycle permits it | Only the newly accepted ID |

These are transfer-scoped simulator rules. Reconnecting after prepared/finished
can retain that status while losing identity; this known limitation is explicitly
tested, not presented as recovery parity. Abort similarly does not rewrite the
existing processing status. The event adapter emits according to its existing
status/generation rules; an identity-only disappearance does not introduce a new
event. Its `studio_late_finish` fault uses the current runtime snapshot, does not
replay a captured old task, and cannot change the model identity/status. Durable
identity, firmware recovery, arbitrary stale-ID events and retransmission/idempotent
configuration remain separate cases.

[The corpus](../../../tests/fixtures/protocol/task-id-corpus.json) freezes 12 original ranges before implementation.
[Verification](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-task-id-01/README.md) includes
actual normal/uppercase IDs, original getter/strict comparison and event consumers,
full-snapshot refusal checks and all prior regressions. This source has not run
against unmodified Studio. Accessory gates, whole upload/Process acceptance and
physical outcomes remain unresolved.
