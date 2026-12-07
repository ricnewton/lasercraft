# PROTO-008: Explicit guest profile setup

10 October 2026. Approved implementation boundary. No runtime, VM, device or cloud call was performed to write this contract. Evidence: OBS-015 guest provenance, OBS-004 session construction, OBS-005 endpoint pinning, and [PROTO-006 retained lifecycle](PROTO-006-explicit-read-only-connection.md).

## Smallest shared flow

Add an explicit local-only `configure_guest_device` action to the existing DeviceService and SessionHandle device-action routing. GUI/attached CLI/MCP call that same action; it does not connect. Strict arguments:

```
{
  "ip": "literal IP",
  "port": 28900,
  "leaf_sha256": "64 hex characters, nonzero",
  "timezone": "Europe/London",
  "expected_identity": {
    "machine_type": "M1 Ultra",
    "laser_power": 20.0,
    "firmware": "optional exact expected firmware"
  },
  "expected_connection_epoch": 0
}
```

No document guards, URLs, DNS names, certificate discovery, Origin/credential/token overrides, profile path or session UUID input. Require explicit port rather than silently assume the observed port. Required machine type/power admit this bounded M1 Ultra 20W packet only; optional firmware, when supplied, must match exactly. Leaf pin is endpoint-specific trust, not proof that a device-specific serial was checked. This packet does not add serial projection or pretend machine type/power uniquely identify a cutter.

Return the existing bounded connection snapshot with required `profile_mode` (`unconfigured`, `private`, or `guest`); no endpoint, pin, credentials or UUID in snapshots/errors/default Debug. Caller already possesses its input; logging it is unnecessary. Existing `device_connection`, `connect_device`, identity/runtime refresh and `disconnect_device` remain the operational flow. Configuration changes neither document revision/history nor dirty state. Connect is a separate explicit action, never a side effect of setup.

Rust boundary: strict serde `GuestProfileSetup` containing typed IP/port/pin/timezone/ExpectedIdentity, and `DeviceService::configure_guest(setup, expected_connection_epoch) -> Result<ConnectionSnapshot, &'static str>`. Validate setup completely before mutation. A crate-private profile builder supplies existing transport credentials; reuse current pin/endpoint validation and preserve legacy private-profile loading. Canonical setup fields are public ip:IpAddr, port:u16, leaf_sha256:String, timezone:String, expected_identity:identity::ExpectedIdentity. configure_guest returns Result<ConnectionSnapshot, &'static str> with fixed codes invalid_guest_profile/device_shutting_down/device_busy/connection_changed/epoch_limit/generation_limit. ExpectedIdentity lives beside PublicIdentity in identity.rs; strict serde and pure validation/matching.

Reject setup when State.closing is true. Accept setup only when no pending legacy read, connecting/connected/disconnecting owner or retiring owner exists; explicit Disconnect must finish first. Under the same device mutex, require the supplied epoch to equal the current epoch, preflight both checked epoch and generation increments before any mutation, then install one immutable profile, reset all identity/runtime caches and errors, and enter configured/disconnected state. Reset avoids presenting an old cutter's observations as current. Attempt/owner tokens remain monotonic; never reuse them. An identical explicit reconfiguration is still a new profile generation. No fallback or silent transition from a failed private profile to guest. No disk persistence in this packet; a saved guest-config format can follow separately if needed.

## Independently constructible fields

| Field | Construction and evidence |
| --- | --- |
| userID | Literal `mk-guest`, shipped default and equals successful OBS-003 capture (OBS-015). |
| userKey | Literal `bWFrZWJsb2NrLXh0b29s`, shipped guest default and equals that same successful capture. Not a personal credential derivation. |
| token | Empty string, matching captured branch; no serial-token cache or provider. |
| Origin | Fixed `atomm://renderer`, observed in all four OBS-004 upgrades. |
| path/function | Fixed `/websocket?function=instruction&id=<UUID>` through existing qualification endpoint. No file channel opened. |
| session UUID | Fresh random UUIDv4 for each new independent connection/one-shot attempt. Already implemented in `device::prepare_read` via 16 random bytes and v4/variant bits. Fresh-per-Connect is existing explicit local policy, not a claim about Studio reconnect-cache lifetime. |
| timestamps/transaction IDs | Existing checked current epoch milliseconds and bounded connection-owner transaction allocator. Not opaque supplied credentials. |
| timezone | Explicit caller value; observed browser-origin field. Validate nonempty bounded ASCII identifier (64 bytes, letters/digits `/ _ - +`); do not claim firmware validates an IANA registry or silently use host timezone. |
| endpoint and pin | Owner-selected literal IP/nonzero port and explicit nonzero DER-leaf SHA256. Cannot be derived from guest constants. Existing verifier retains TLS signature/private-key proof. |
| expected identity | Explicit caller expectation checked against fresh machineInfo; not derived from guest fields or trust-on-first-use. |

None of the captured admission inputs now needs a cloud connect-sign response or credential scrape for this explicit guest mode. No promise of acceptance on arbitrary firmware, pairing-required/reset devices or another owner's unit follows.

## Identity checking must precede later stages

Before this packet, PrivateIdentityProfile validated endpoint/credentials without ExpectedIdentity; admission checked structurally valid code-zero machineInfo and projected PublicIdentity. Add one pure expected-identity predicate with exact finite power comparison and bounded strings (existing public identity maximum 80 bytes). Missing required identity values are mismatch, not permission to continue.

Apply the predicate after fresh machineInfo and before marking connected or refreshing a cache. For runtime paths, it must run before `/v1/device/runtime-infos` is sent; checking only the final controller result would be too late. Existing `RetainedInstructionSession::read_runtime` and one-shot `qualify_runtime_once` combine both stages internally, so provide an additive expected-identity-aware variant/internal optional gate at the machineInfo boundary. Keep legacy public entry points behavior-compatible. Admission mismatch closes the owner; connected refresh mismatch retires it with bounded `identity_mismatch`, preserves prior same-generation successes, sends no runtime request and does not retry. Use the captured profile's expectation consistently for both one-shot and retained paths.

Existing 3 s connect/I/O, 8 s operation deadline, 32 unsolicited message budget, 65545 byte instruction cap, monotonic IDs, epoch/owner cancellation and no-extra-send rules remain unchanged. No application POST, pairing button request, heartbeat/poll, reconnect, trust downgrade or cloud request is added.

## Synthetic acceptance before any later qualification

- Pure guest builder yields exact credential constants, Origin and empty token; strict serde rejects unknown fields, caller credentials, invalid endpoint/pin/timezone/identity, oversized inputs and epoch overflow without mutation.
- Profile setup sends no network bytes; stale epoch, busy owner and pending legacy read reject atomically. Valid replacement clears observation caches and invalidates old completions, while document/history metadata stays unchanged. Legacy private profiles continue working unchanged.
- Inject random/clock failures; no deterministic UUID fallback. Two independent Connects generate distinct UUIDv4 values; one retained owner keeps its UUID and monotonic IDs across manual reads.
- Local fake TLS/WS peer proves exact guest parity then identity, explicit pin/signature failure before application requests, refused/button-required parity terminal with no fallback. Identity mismatch/missing expected field prevents connected admission and prevents runtime stage on retained and disconnected paths.
- Attached CLI/MCP strict schema uses the same controller; privacy canaries and expected endpoint fields are absent from snapshots/errors. Setup→Connect→manual read→Disconnect works against a synthetic peer; no implicit Connect after setup or retry after failure.

## Remaining evidence gaps

Fresh guest construction itself has not yet been independently qualified on the owned cutter; previous independent runs used a historical private profile now known to equal these constants. Guest acceptance lifetime, firmware changes, pairing/factory reset, token semantics and necessity, timezone validation and Studio reconnect UUID caching remain unresolved. Certificate reuse across devices is unknown, so the pin plus public model/power does not establish serial uniqueness. Discovery/trust acquisition are separate; user supplies endpoint and pin. A later root-owned bounded parity→identity experiment may qualify the constructed mode within the already authorized read-only scope after reviewed synthetic checks. No new permission gate is implied by this design packet.
