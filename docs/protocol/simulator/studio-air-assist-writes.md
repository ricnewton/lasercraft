# Legacy air-assist settings writes

This slice extends the earlier read-only accessory contract with exactly two
source-derived setters. It supersedes only that document's statement that all
legacy air-assist writes are refused; other unsupported config/pump writes stay
refused. Source authority is the immutable
[`simulator-air-assist-write-contract-01`](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/simulator-air-assist-write-contract-01) packet (52 original
assertions, 28 source ranges). Implementation evidence is
[`simulator-air-assist-write-01`](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/simulator-air-assist-write-01).

Both requests use PUT `/v1/device/configs`, params `{}` and one of these bodies:

```json
{"alias":"config","type":"user","kv":{"airassistCut":2}}
{"alias":"config","type":"user","kv":{"airassistGrave":3}}
```

The stored values are dimensionless legacy gears. Original Settings offers 0–4;
the model accepts exact integers only, including zero. Bools, integral floats,
strings, huge/out-of-range integers and extra/combined/unknown fields are refused
before mutation. Ordinary correlation IDs and existing guest/current-owner guards
apply. Accepted writes return empty data with transport code zero. This is a model
acknowledgement; the original caller consumes no particular successful payload.

Only the selected `air_assist.cut` or `.score` changes. The other gear and presence
state remain unchanged, including when presence is `off`. No physical AUTO-knob
guard is inferred. Existing GETs provide explicit readback and remain pure reads.

The reviewed **model admission policy** requires IDLE and no transfer of any
phase, marking, either Distance adapter, firmware reservation or reboot. This
includes IDLE firmware plan/staging phases and an aborted transfer still retained
by its owner. It is not a claim that physical firmware imposes these restrictions
or that Studio disables the legacy fields during a job. Neither prepared/uploaded
artifacts nor geometry, head, motion, job identity or events are rewritten.

Reconnect and the model firmware reboot retain gears; full reset restores the
existing observed-derived fixture: presence `on`, Cut 4, Score 1. These persistence
rules are model choices, not physical durability evidence. The existing explicit
out-of-band `air_assist` operator action keeps its separate contract unchanged.

The original Settings callback immediately updates local UI and drops the API
promise. It performs no automatic readback or rollback after transport refusal.
The independent replay retains this behavior: an optimistic UI level is never
treated as proof of device write success. Actual process snapshots and explicit
GET replies establish accepted/refused model changes.

V2 pump settings remain a separate serial-keyed client-local store and actual
75–100% Settings slider. This adapter does not implement its pairing, actuation,
AUTO/manual modes, alternate POST `/config/set`, or a generic config setter.
Tools/accessories and the other twelve-family scope remain incomplete; this slice
does not establish whole Settings, physical airflow or hardware compatibility.
