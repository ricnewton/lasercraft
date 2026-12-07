# Studio machine-lock read

The exact admitted request is GET `/v1/peripheral/param`, params
`{"type":"machine_lock"}`, data `{"action":"get"}`. Replies contain only
`{"state":"on"}` or `{"state":"off"}`. Other methods, extra or missing keys,
wrong types and vendor writes remain refused. The read never changes model state.

The request, on comparison and USB-key guard are source-derived. The pinned
connectInfo transform produces `usbKeyIsLock: state === "on"`; the original
`usbKey.check` blocks when that value is false or absent. The original aggregate
drops a refused entry, so refusal also blocks this guard. The independent probe
executes the original request/default/merge, response wrapper, single-member
aggregate and guard against on/off, missing/wrong state and refusal. Seven byte
ranges and both shipped archive digests are pinned in
[machine-lock-corpus.json](../../../tests/fixtures/protocol/machine-lock-corpus.json). Transport, logging and the
callable-type helper are explicit collaborators; no consumer body is rewritten.

Operator model input:

```json
{"action":"machine_lock","locked":false}
```

Exactly `action` and boolean `locked` are required. Query exposes
`machine_lock_locked`; reset restores **true**, the explicitly modelled normal
on state. Instruction reconnect preserves it. Neither the name nor its default
claims an attached USB key, physical interlock, hardware actuation or firmware
persistence. The setting remains independent of `auto_guards.usb_key`, the
existing automatic-Distance model input. Changing either does not change the
other. This preserves the accepted model route contract and permits independent
failure injection; it does not claim physically coherent joint guard semantics.

[Verification](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-machine-lock-01/README.md)
uses a standalone process and independent wire helper. Actual on/off replies
are fed to the original consumer. Strict refusal cases compare the entire
snapshot, including non-default position and startup flags. Reconnect, reset,
processing-state persistence and the existing one-shot refusal fault are covered.
A consumed fault intentionally clears that fault; ordinary reads do not.

The preceding [actual source04 startup](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-connection-02/README.md)
reached Ready with normal flags and displayed the interrupted-homing prompt for
that abnormal model state. It still refused machine_lock. This new read has not
been deployed to Studio. Ordinary Process remains unproved: gap, drawer/heighten,
smoking-fan gates and caller taskId-bearing upload configuration are separate
remaining cases. No taskId, transfer/configuration or event behavior changes here.
