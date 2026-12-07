# Firmware update persistence and recovery

The current implementation is scoped to the independently pinned loopback M1 Ultra
20 W simulator. Simulator success does not establish physical installation.

An application database has one cooperative lifetime OS lease. Controller/worker
clones retain it until the final owner exits; a timed-out shutdown cannot release
it while an old worker still runs. Stable lockfiles are never unlinked. The trusted
directory/alias limits are recorded in the lease verification evidence.

Before any update I/O, the worker reserves a bounded immutable receipt containing
endpoint/pin, model/power, previous/target version, package digest/size, receipt ID
and historical binding. Image bytes remain separately cached. Receipt transactions
require SQLite FULL synchronous mode. Before commit bytes, a fallible callback
persists CommitMayHaveBeenSent; failures prevent commit. Successful persistence
followed by cancellation still means uncertainty. No automatic retry is allowed.

Startup loads the receipt under the lease before remembered-device connection or
image-cache loading. Historical IDs are audit data; recovery uses a fresh binding.

| Durable state | Startup behavior | Explicit resolution |
| --- | --- | --- |
| Prepared | Interrupted; ordinary work blocked | Exact previous identity in both exchanges plus fresh idle runtime → PreviousIdentityReview → Clear interrupted update; persist NotCommitted before NotInstalled |
| CommitMayHaveBeenSent | OutcomeUnknown; ordinary work blocked | Exact target identity plus idle runtime → IdentityReview → Accept version; persist Accepted before Succeeded |
| NotCommitted | Restore previous expectation, disconnected; no unresolved reservation | A newer different remembered selection takes priority; fresh admission required |
| Accepted | Restore target expectation, disconnected | A newer different remembered selection takes priority over resolved history |

A Prepared record cannot accept target firmware, upgrading state or unrelated
identity. Failure/cancellation remains Interrupted. A committed/uncertain record
cannot be resolved from the previous version. The probe is read-only and grants no
ordinary operation authority. Resolution keeps the selected identity expectation,
changes generation/epoch, invalidates previous permits and requires reconnect.
Accepted simulator identities are private capabilities bound to the exact loopback
endpoint, certificate pin, model, power and version. A fresh selection is installed
at the new generation; only reconnect with the exact expected identity grants live
operation authority. Generic guest reconfiguration clears the capability. Frame
and upload recheck current generation, epoch, owner and connection before opening
transfer operations. Resolved NotCommitted history restores the prior identity so
a cancelled later update does not lose an earlier accepted version.

Persistence failure retains review/reservation. No fake image is constructed for
recovery, and no historical transfer progress is invented.

Evidence: [durable recovery](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/firmware-durable-recovery-20261021/README.md),
[Prepared recovery](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/firmware-prepared-recovery-20261021/README.md), and
[process ownership](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/firmware-storage-lease-20261021/README.md).
Partial commit/lost-acknowledgement crash qualification and physical operation
remain separate gates. Native Auto-measure and Process
entry after target acceptance are covered by [post-update authority evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/firmware-post-update-authority-20261021/README.md).

[Post-update native framing](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/firmware-post-update-framing-20261021/README.md)
qualifies exact transfer, independently simulated motion, Stop and reconnect.

[Post-update native job upload](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/firmware-post-update-upload-20261021/README.md)
qualifies exact candidate transfer and independently simulated execution through
normal discovery, after explicit firmware acceptance and reconnect.

[Accepted restart](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/firmware-accepted-restart-20261021/README.md)
qualifies a fresh process restoring the accepted identity while disconnected,
followed by native reconnect, Auto-measure and ordinary job execution.

[Lost acknowledgement](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/firmware-lost-ack-20261021/README.md)
qualifies real-process transport uncertainty when the simulator applies/reboots
before returning commit acknowledgement. [Partial write composition](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/firmware-lost-ack-20261021/partial-write.md)
qualifies the production writer's nonzero commit prefix, terminal failure without
resubmission, and durable uncertainty restored with a fresh binding. It does not
inject a partial write through the complete Pump or kill the app at that exact
boundary. These scopes complement the native process-restart evidence above.

[Independent adapter journeys](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/firmware-adapters-20261021/README.md)
qualify named CLI commands and MCP mutation tools through update, stale-request
rejection, probe, explicit acceptance and fresh reconnect. [Official download](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/firmware-online-download-20261021/README.md)
qualifies the real GUI catalogue/download, precommit cancel and verified cache
restoration, including a repeat update from a previously accepted simulator version.

[Rendered Studio reference and native alignment](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/firmware-studio-reference-20261021/README.md)
records the actual offline check and explicitly labelled offer/progress visual
fixtures. Native percentage/bar rendering,720px modal geometry, scrolling, resize
and precommit cancellation are verified against the independent simulator.
Percentages describe measured download/transfer bytes, never installation certainty.
