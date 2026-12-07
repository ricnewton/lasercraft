# Accessory settings editing

Status: implemented, 18 October 2026, with [normal native editing and adapter evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/accessory-settings-editing-20261018/README.md), [modelled failure outcomes](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/settings-recovery-20261018/README.md), [full native simulator reconnection](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/settings-native-reconnect-20261018/README.md), and [keyboard/resize qualification](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/settings-keyboard-20261018/README.md). Multi-device recovery, exhaustive focus paths and physical-device qualification remain open.

## Scope and evidence

Add editing only for the captured M1 Ultra legacy Accessory Information controls: Cut, Engrave, and Purifier working time after processing. Preserve the connected Device settings route and disconnected My devices route. Do not introduce a global Recommended control, modify document process accessory policy, or infer accessory inventory from configuration values.


Matching-state loading captures live in [`simulator-device-info-settings-20261018`](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/simulator-device-info-settings-20261018). Independent request fixtures live in `simulator/tests/fixtures/device-settings-writes/corpus.json`. These freeze source-derived requests and modelled acknowledgements/durability. The [actual Studio edit capture](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/studio-settings-edit-20261018/README.md) records Cut2, Engrave3, paired timeout45 on Enter, and a successful aggregate read after reopening. Reopening Studio's dialog alone can reflect optimistic local state and is not proof of device readback; the capture separately correlates that GET and its outcome.

## Exact typed operations

Expose validated variants equivalent to CutLevel, EngraveLevel and PurifierTimeout. GUI, CLI and MCP use the same typed connected controller. No arbitrary key/value or generic setter is public.

| Control | Allowed value | Exact PUT data.kv |
|---|---|---|
| Cut | integer0..4 | `{"airassistCut":n}` |
| Engrave | integer0..4 | `{"airassistGrave":n}` |
| Purifier working time after processing | integer1..600 seconds | `{"purifierTimeout":n,"EXTPurifierTimeout":n}` |

All use `/v1/device/configs`, empty params, alias `config`, type `user`. Timeout is one paired write, never two requests. The source caller's `key: setPurifierTimeout` is an API option, not an established wire field. Other configuration writes remain unavailable. Zero remains a valid observed value where the getter permits it, but is not a valid timeout edit. Never turn a missing or malformed read into a default write.

## Admission and execution

Require expected connection epoch, current connected owner, and the shared exclusive operation reservation. Preserve existing identity, cancellation, retirement and operation guards. A dialog closing cancels presentation interest; it must not imply an already sent device write was undone.

Legacy air editing requires current source-qualified evidence: accessory state on and V2 source predicate false. Reuse `accessory_settings::project_settings`; populated numeric levels alone do not authorize a legacy control. Unknown or contradictory visibility remains unavailable. Timeout editing requires valid current observations of its relevant fields; do not invent a purifier attachment requirement unsupported by the source.

Use the retained transport and bounded identity/read infrastructure. Preflight frame construction, transaction-id range, timestamps and deadline before any request. Reserve the complete operation; check current identity and configuration/accessory eligibility, send exactly one typed PUT, accept only an eligible correlated acknowledgement, then read the existing aggregate settings tuple. Do not release the reservation between write and confirmation or route through a disconnected one-shot fallback.

For a confirmed result, readback must match the target field; timeout requires both fields to equal the requested value. Preserve all unrelated observations. Publish actual readback even when it disagrees, with an explicit mismatch outcome rather than a fabricated successful value. Epoch, owner token, generation and attempt must still match at publication. Settings operations grant no motion, processing or accessory-process-policy authority.

## UI and failure states

Keep captured labels and radio choices. Timeout accepts whole seconds1..600; invalid text stays local, with an actionable validation message and no send. Editing other settings remains unavailable. Distinguish editable intent, pending operation and confirmed device observation. Prevent overlapping commits while retaining responsive Escape/close and focus containment.

Represent failure according to what is known:

- Before send: no device change attempted.
- Device rejection: show rejection; do not report success or silently change the observed selection.
- Write possibly sent but acknowledgement lost: outcome unknown; do not retry the write automatically.
- Acknowledged write but readback failed: write acknowledged, current setting unconfirmed; do not claim rollback.
- Valid readback differs: show observed value and mismatch.
- Connection changed: remove stale observations and require current-connection recovery.

Offer refresh/reconnect recovery according to the existing owner lifecycle. A refresh retry is distinct from repeating a write. Current read failures can retire the connected owner, so recovery must not promise same-connection Retry where no owner remains. A later successful read establishes the current value, not whether every earlier intermediate write succeeded.

Studio's source updates local deviceInfo immediately and does not await acknowledgement/readback in these handlers. Lasercraft's confirmed-observation behavior is an intentional robustness requirement, not a claim of identical optimistic or error presentation.

## Acceptance

Core and transport tests must cover exact frozen tuples, boundaries, invalid types, no extra requests, readback match/mismatch, equal timeout pair, wrong-id replies, matching-id events, nonzero device codes, cancellation, deadline expiry, acknowledgement loss, readback failure and late completions. Invalid admission, unknown eligibility, competing operation, stale epoch and retired owner must send nothing. Readback must not accept a prior operation's response.

Independent simulator tests must establish intended-only mutation, atomic refusal with unchanged complete state, existing single air-assist semantics, reservation/owner protection, aggregate readback and reset defaults. Socket tests check correlated acknowledgement and same-process readback. Simulator state retention is modelled and does not prove firmware durability.

Session, CLI and MCP adapters independently validate the same typed operation and surface uncertainty without bypassing guards. Native GPUI acceptance uses a private display and standalone simulator: connect, open settings, use pointer and keyboard to change Cut/Engrave, edit timeout, observe pending then confirmed state, close/reopen, and recover from refused/uncertain requests. Verify invalid input, focus, Escape, scrolling, resize and no accidental extra commit. Check simulator traffic and state as well as visible selected values. The authored document and ordinary process policy must remain unchanged.

Reference acceptance separately correlates actual unmodified Studio pointer/keyboard actions with request timestamps and replies. Retain before/edit/reopen images, exact requests and process/source pins. Local DOM selection or reopened text is presentation evidence; only an observed GET/reply establishes reference readback. Artifact pull and cleanup success must be checked independently from a script's UI-success status.

## Open facts

### Deterministic recovery fixtures

The operator-only `settings_fault` action arms one modelled fault on the sole
admitted instruction owner. It binds a monotonically allocated token to that
owner generation and connection. Supported kinds are `refuse_write`,
`disconnect_after_write`, `disconnect_readback`, and `hold_write_ack`. Only a
valid, admitted settings PUT consumes an armed fault: identity/configuration
preflight reads and invalid requests do not. Ordinary idle and owner guards
still apply. Conflicting fault controls are refused.

Refusal precedes mutation. Post-write disconnection follows mutation but omits
the acknowledgement. Readback disconnection follows mutation and acknowledgement
and applies only to the same owner's exact aggregate settings GET. Held writes
mutate once and wait for `settings_release` with the exact token; the five-second
hold expires by closing without acknowledgement, never by inventing success.
Armed/readback gates expire after thirty seconds. Retirement, reset and shutdown
discard the gate; stale tokens cannot affect a subsequent owner. These are
deterministic test semantics, not claims about firmware timing or fault behavior.

Native recovery acceptance must record the actual pointer write, visible outcome,
controller observation, independent simulator mutation and exact PUT count.
Closing/reopening a pending dialog must neither repeat nor cancel its admitted
write. A later read after reconnect must show the actual current value. Fixture
configuration/reconnection through the shared API is explicitly not GUI-connect
acceptance. Retained frame observers require positive and negative qualification
before capture results become visual acceptance.

The observed timeout edit commits on Enter in one captured case. Blur behavior, debounce/coalescing, duplicate-value suppression, common API error presentation/retry behavior, actual firmware acknowledgement shape, device-side durability and power-loss behavior remain open. The simulator capture narrows request and reopen behavior only. No physical device trial is authorized by this contract.
