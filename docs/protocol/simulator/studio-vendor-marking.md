# Studio vendor marking adapter

This is the independent simulator's model of the source-consumed M1 Ultra marking transport. It preserves `/simulator/marking/v1` and `/simulator/marking/v2` and their client-facing schemas. It does not prove physical capture behavior or complete marking/UI parity.

Pinned evidence: [`simulator-vendor-marking-contract-01`](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/simulator-vendor-marking-contract-01), 35 original-fragment cases and 39 ranges from the installed Studio/extension archives. `proposal.md` records per-field provenance and missing physical facts. This implementation follows the consequential review's stricter model admission and asynchronous ownership rules.

## Requests and reservation

Only PUT `/v1/peripheral/param`, params exactly `{"type":"calibrate_area"}`, data exactly `{"action":"enter"}` or `{"action":"exit"}` is accepted. It uses the existing envelope, ordinary integer IDs 0..65500, timestamp, instruction role and guest parity guards. Successful acknowledgement data `{}` is modelled, not observed firmware content.

The source opens with exit then enter. Enter requires `--studio-events`, model IDLE and no transfer, either Distance adapter, any marking adapter, or firmware plan/update/reboot reservation. The vendor reservation has current instruction owner/generation and a process-lifetime non-reused attempt token. It leaves runtime status, head position, task identity and accessories untouched. Other resource operations continue to see the shared marking reservation while status remains IDLE.

An empty exit is harmless even during unrelated work. An active exit can release only this owner's vendor attempt. Exit refuses against a model marking reservation; duplicate enter refuses. Exit does not finish a job or create an IDLE transition. Normal acknowledged exit permits another attempt on the same connection. Reset and instruction disconnect discard the reservation; a file-role disconnect does not.

No vendor shape, End, Done, Cancel, point-read or geometry-upload endpoint is added. Guide Start, Undo, shape selection, point rounding, shape limits, End geometry and Done storage belong to the original Studio client. End leaves this reservation active until the client's eventual exit. Polygon and Line use exactly the same transport as Rectangle and Circle. The simulator neither copies the Circle reducer into this adapter nor repairs original client geometry defects.

## Operator capture and ordering

Existing operator `move` supplies model X/Y, numeric non-boolean finite values within 0..300, with range admission before conversion. That is an independent model domain, not a measured hardware bed.

`{"action":"vendor_mark_point"}` requires an active vendor attempt. It snapshots position, owner, generation and attempt before any await and emits one unrounded point. It does not move a head or generate a physical button event. The event is:

```json
{"type":"request","method":"NOTIFY","url":"/laser_head/status","params":{},"data":{"level":"notice","module":"LASER_HEAD","type":"MODE_CHANGE","info":{"x":10.0,"y":20.0}},"timestamp":1700000000000,"transactionId":1}
```

The outer NOTIFY envelope is modelled from observed idle MODE_REPORT frames; the MODE_CHANGE payload is source-derived. Timestamp is model epoch plus virtual clock and transaction ID is the bounded transport counter, not an attempt token. Ordinary MODE_REPORT continues independently and does not capture a source modal point.

One async delivery lock orders status sends, point admission and vendor acknowledgements. Earlier startup IDLE must finish before enter acknowledgement. While a vendor reservation is active, status updates do not introduce an IDLE notification that would close the source modal. Point sends revalidate exact attempt identity and owner under this lock. Exit retires queued point work; later attempts cannot receive its payload or be cleared by its cleanup. Failed/ambiguous sends close that instruction generation. Bytes already delivered to a peer cannot be recalled.

Explicit test/operator controls are isolated from model-v1/v2 fault selectors:

- `vendor_mark_hold`, with exact `stage` (`startup`, `point`, `reply`) and boolean `enabled`, holds/releases the specified admission boundary. It adds no timeout or implicit geometry completion.
- `vendor_mark_abort`, with no other fields, retires the active vendor attempt or pending vendor acknowledgement and closes its instruction generation.
- Model `mark_point`, malformed-point/flood selectors and generic nonempty fault selection refuse during a vendor attempt. They cannot mutate a vendor event using model marking IDs/schemas.

Held point work wakes on attempt retirement or socket close. Held replies and status sends wake on socket close; reset releases all gates and closes sessions. Successful normal cancellation has no automatic return motion. Tokens are retained across model reset and never reused during the process lifetime.

Reset denies new websocket role upgrades while it drains old sockets. Otherwise an old file-role close can hold reset open after the instruction owner has disappeared, allowing a new acknowledged attempt to be erased by reset's final fixture replacement. A process test pauses that file-role close, proves replacement admission is refused, then resumes cleanup and admits a fresh attempt.

## Proof and limits

Focused process tests use the independent wire harness and actual TLS subprocess. Actual exchanges/events are retained and passed into independently extracted original request executor, modal, parent close/confirm and event dispatch functions. The consumer declares its code-to-success, inter-service wrapper, Vue, storage and geometry-filter seams. Synthetic negative mutations of actual frames are labelled separately from captured frames. Full prior simulator regressions remain required.

The wire has no marking attempt ID. FIFO/internal generation guards cannot distinguish a newly received old exit from the current exit, nor an old point already delivered before reopen. The source corpus proves hidden points are ignored but indistinguishable coordinates are accepted after reopen, and identifies its retained anonymous listener. Arbitrary same-generation replay protection is not claimed.

Actual unmodified Studio modal reachability, overlays, End/Done/Cancel journeys and physical button/units/calibration remain separate gates. No camera/media, firmware expansion or whole twelve-family completion is claimed by this adapter.
