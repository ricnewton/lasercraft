# Startup homing and calibration reads

The read adapter below is the historical baseline. Deliberate `go_home` now has
a separate [guarded Home lifecycle](../../design/device-home.md), including an
independent simulator clock and explicit completion event; its model timing and
origin do not establish physical homing behavior.

This bounded adapter follows the refused tuples and prompts from the
[actual Studio connection](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-connection-01/README.md).
It implements reads and explicit operator model inputs. It does not execute a
vendor homing command, calculate physical calibration or persist a vendor setting.

| Exact GET request | Reply | Provenance |
| --- | --- | --- |
| `/v1/laser-head/parameter`, params `{}`, data `{action:"getResetInterrupt"}` | `{resetinterrupt:boolean}` | Property name/raw consumer projection source-derived; boolean domain/default false modelled. Firmware representation unobserved. |
| Same route/params, data `{action:"is_homeing"}` | `{state:0}` or `{state:1}` | Original consumer tests strict numeric equality to 1; model uses 0/1, default 0. |
| `/v1/peripheral/param`, params `{type:"crossred_Offset"}`, data `{action:"getSN",sn:"",type:"drivingLaserSN"}` | `{sn:string}` | Request and response field source-derived; default `SIMULATOR-LASER-20W` synthetic. Empty model serial permitted. |
| Same route/params, data `{action:"get",offset:"1".."4",type:"Zcontrol"}` | `{value:"X… Y… Z…"}` | Four exact startup requests and coordinate parser source-derived; all default coordinates zero, modelled. |
| Same route/params, data `{action:"get",offset:"1".."2",type:"drivingLaser"}` | Same point encoding | Existing synthetic fixtures preserved: (1,2,5) and (3,4,15), now operator-controlled. |

Admission is required. Other methods, additional fields, wrong field types,
unknown offsets/types and nonempty request `sn` are refused. Vendor writes,
`go_home`, other tool serial channels and photo calibration remain unsupported.
Read replies never change processing state or clear a fault/guard implicitly.

Operator JSON examples:

```json
{"action":"startup_homing","interrupted":true,"active":false}
{"action":"laser_serial","value":"SIMULATOR-REPLACEMENT"}
{"action":"calibration_point","type":"Zcontrol","offset":"1","point":{"X":2.5,"Y":-4,"Z":9}}
```

Each command requires exactly those keys. Both startup flags must be booleans.
The serial is 0–64 ASCII letters, digits, underscores or hyphens. Each point
requires finite numeric X/Y/Z (booleans excluded), range −1000…1000, with at most
six decimal places. These bounds are local model policy; no physical range or
unit accuracy is asserted. Decimal encoding preserves accepted point values and
avoids scientific notation, which the original parser does not recognize.
Query exposes all three model fields; reset restores defaults. Startup flags
are independent of the existing automatic-Distance `auto_guards` operator inputs:
this read adapter does not claim a coherent physical homing state machine.

The original `checkResetInterrupt` catches refusal and sets `resetInterrupt=true`;
`homingStatus` catches refusal and returns true. `getCalibData` catches refusal or
an invalid nonstring value and returns zero coordinates. On the tested head-3
laser branch, `checkHeadSnCode` invokes its calibration prompt on a rejected serial
request, but accepts a successful serial reply even when its serial is empty.
This is why generic failure can produce a calibration prompt despite no measured
calibration difference. Other tool branches and stored serial comparisons have
not been accepted. No fabricated calibration-complete bit is introduced.

[The independent corpus](../../../tests/fixtures/protocol/homing-calibration-corpus.json) pins 17 original byte
ranges, nine accepted tuples, 56 refusal tuples, defaults and original-consumer
cases. `lab/m1-ultra-homing-reference.mjs` verifies the shipped archives and runs
the original request executor, coordinate parser and scoped extension methods.
Actual simulator replies also pass the original transforms. Network transport,
logging, device-info storage and the dialog callback are explicit collaborators;
unrelated head display metadata is symbolic. No consumer body is rewritten.
The previous real Studio run used source6bad; this new adapter needs a separately
reviewed immutable deployment and actual UI rerun before claiming those prompts
are resolved in Studio.
