# Legacy air-assist and task-label reads

This bounded slice implements three exact GET requests after existing guest
admission. It supplies independent model values, not physical pump operation.
[The corpus](../../../tests/fixtures/protocol/accessories-corpus.json) pins original descriptors, parameter merge,
GET/empty defaults, response transforms and the separate V2 local-storage path.

| URL | Params | Data | Response |
| --- | --- | --- | --- |
| `/v1/device/configs` | `{}` | `{"alias":"config","type":"user","kv":["airassistCut","airassistGrave"]}` | Explicit integer `airassistCut`, `airassistGrave` |
| `/v1/peripheral/param` | `{"type":"airassist"}` | `{}` | Explicit `state` string |
| `/v1/device/configs` | `{}` | `{"alias":"config","type":"user","kv":["taskId"]}` | Same transfer-scoped `taskId` as runtime-infos |

No `action:get` is present in the air-assist request. Other key sets/order,
extra fields, setters and routes remain refused. This deliberately narrow
allowlist is model policy, not a claim that firmware rejects all those variants.
The full 15-key startup config query remains unsupported; known keys do not
justify invented values for the rest.

## Value provenance

OBS-018 recorded one
same-owner read with state `on`, Cut 4, Score (`airassistGrave`) 1 and empty
`airassistV2_app`. Those values initialize this model as an observed-derived
fixture. They are not a current hardware observation, AUTO-knob reading or
pump-performance assertion. Independent preparation supports levels 0–4 per
PROTO-010;
the simulator's exact-integer 0–4 validation is a bounded model policy, not a
source-proved firmware validator. The `off` model value exercises the original
consumer's false branch; only `on` was observed in that capture.

The operator can change the tuple explicitly:

```sh
cargo run -p lasercraft-simulator -- operator --ready target/my-simulator/ready.json \
 request '{"action":"air_assist","state":"off","cut":0,"score":4}'
```

Only these four fields are accepted. Boolean, fractional, string, null and
out-of-range levels, missing/extra fields and unknown states fail without changing
any model state. `query` exposes the tuple under `air_assist`; reset restores the
fixture and retires prior protocol owners. This operator action is not a vendor
setter. Device reads cannot change the tuple or processing state.

A V2 air pump is attached by giving its firmware version, which machineInfo
then reports as `firmware.accessories.airassistV2_app` (`""` detaches it):

```sh
cargo run -p lasercraft-simulator -- operator --ready target/my-simulator/ready.json \
 request '{"action":"air_pump_v2","firmware":"V1.0.4"}'
```

The toolpath preview reads the pump's flow from the `M15` that Studio writes
after `M204` in each laser block head (`requested_v2_flow`, 1–3900), apart from
the original pump's level before `M4010`.

The task-label getter executes the original descriptor/transform and returns
exactly the existing runtime label: empty before configuration and
`SIMULATOR-TASK` for a legacy configured transfer, or the exact caller ID from the
[later task-identity adapter](studio-task-id.md). It remains consistent through
Start, pause, resume and Stop. The legacy constant label does not establish unique
job identity, persistence, interrupted-task recovery or firmware task ownership.

## Studio consumer boundary

Original source projects legacy `state === "on"` to `hasAirassist`. Its config
transform maps missing values to UI zero and passes a nonempty wrong string
through; it is not a strict typed device-data validator. The simulator always
returns explicit integer fields. Missing and zero are therefore never conflated
when constructing its reply.

V2 data is separate. Original `setAirPumpData` and `setAirFlow` read/write a
serial-keyed client-local store; the probe executes them against an isolated
in-memory store and demonstrates local defaults. These defaults are not supplied
by the legacy device reads. Identity retains the prior empty V2 firmware string;
this slice adds no simulated V2 attachment or settings. The transport boundary
is stubbed in the original probe; complete Studio startup is not executed.

[The verification packet](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-accessories-01/README.md)
retains actual wire-read data, original consumer results and all regression checks.
Tools/accessories remain incomplete: physical lock/tool lifecycle, V2 settings,
other accessory state and vendor writes need their own contracts. Calibration,
camera, firmware and opaque parts-control behavior are unchanged and unclaimed.
