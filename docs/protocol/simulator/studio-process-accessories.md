# Ordinary planar Process accessory guards

This adapter implements four exact admitted GET requests to
`/v1/peripheral/param`, each with only params `{"type":"…"}` and data
`{"action":"get"}`:

| Type | Reply | Original consumer |
| --- | --- | --- |
| heighten | `{state:"on"|"off",door:"on"|"off"}` | Strict on comparisons produce heightenStatus and heightenDoorStatus. |
| gap | `{state:"on"|"off"}` | Strict on comparison produces gapCover. |
| drawer | `{state:"on"|"off"}` | Strict on comparison produces drawerStatus. |
| smoking_fan | `{exist:boolean}` | Raw exist projects to smokingFan; the planar guard uses its truthiness. |

Fields and comparisons are source-derived. Fan boolean type is model policy:
source also considers a nonempty `"off"` string truthy. The simulator emits only
booleans, avoiding that ambiguity. No raw firmware reply type was newly observed.
All other methods, keys, types, setters and actions remain refused. ext_purifier
is still unsupported: it appears in connectInfo but is not a dependency of these
ordinary planar guard checks.

Atomic operator model input (these are the reset defaults):

```json
{"action":"process_accessories","gap_closed":true,"drawer_closed":true,"heighten_present":false,"heighten_door_closed":false,"smoking_fan_present":true}
```

Exactly those keys and strict booleans are required. Query returns them under
`process_accessories`; reads do not modify them, and instruction reconnect
preserves them. Defaults represent a normal model fixture, not a physical
installation. All 32 boolean combinations are supported for failure injection;
no extra physical relationship is inferred. In particular, an on door with an
off heighten state does not satisfy the original support guard: it combines
heighten AND door. The five flags are independent of auto_guards, machine lock,
adsorption mat and lifecycle Start/interlock controls. The original guard can
observe a static mat and block the ordinary non-mat case; this packet does not
silently rewrite that existing model setting.

The original normal upload guard order checks gap, then support, then head/lock,
then fan (other earlier/later guards still apply). For ordinary LASER_PLANE,
`updateBoardInfo` propagates getter values from deviceInfo into reactive state.
The support guard permits **drawer OR (heighten AND door)**; missing both blocks.
A missing/false gap or fan blocks its corresponding guard. The source support
map differs for cylindrical, knife, printing and other modes; no complete
acceptance for those workflows follows from this planar slice.

[The independent corpus](../../../tests/fixtures/protocol/process-accessories-corpus.json) pins 15 original byte
ranges, including both mode enums, the support map, exact getter transforms,
board propagation, guard bodies, order builder and request/response machinery.
It executes all32 boolean combinations, all-refused startup, fan truthiness and
static-mat rejection. Reference collaborators implement transport, plain storage,
logging, translation identity, error collection and decorator/dispatch capture;
other upload guards are listed but not executed. Actual process replies are
passed through the same original consumers in
[verification](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-process-accessories-01/README.md).

This source has not run in Studio. Normal getter projections permit the scoped
source checks; they do not prove a complete Process journey, clean tool state,
transfer, Preview, operator Start, physical safety or accessory actuation.
