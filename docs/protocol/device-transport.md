# Local identity transport foundation

`app/src/transport.rs` provides one synchronous, short-lived identity exchange. `exchange_identity_local` remains restricted to an explicit **loopback** TLS/WebSocket endpoint. The separately named `qualify_identity_once` accepts only an explicitly configured literal IP endpoint for an experimental one-shot identity check. Both call `identity::start_identity`, send that fixed binary request once, and wait for the matching response. Neither exposes a generic device-command sender or connects to the GUI, ordinary CLI, or MCP adapters.

The caller supplies the socket address, TLS server name, exact SHA-256 pin of that endpoint's DER leaf certificate, opaque session ID, and full `Origin` value. The transport constructs `/websocket?function=instruction&id=<percent-encoded session ID>`, uses TLS with a pin verifier, and delegates TLS 1.2 and 1.3 handshake-signature verification to rustls's supported algorithms. Exact-leaf pinning intentionally replaces ordinary root/hostname, certificate-date and OCSP checks for this narrow endpoint; it does **not** waive proof of the private key. There is no accept-all or unpinned fallback.

The caller also supplies connect, socket I/O, and overall deadlines. An overall watchdog closes the socket at its deadline, even if a peer keeps a blocking read active. Incoming WebSocket messages are limited to 65,545 bytes (ten envelope bytes plus a 16-bit body); text and malformed binary messages fail. Up to 32 unsolicited binary events or control messages may precede the matching identity response. Tungstenite may answer an incoming WebSocket Ping with a protocol Pong; that is not another identity application request. A disconnect, timeout, invalid response, or device error ends the one-shot exchange. No retry occurs.

The qualification entry point derives TLS and HTTP authority from its literal IP, requires a caller-supplied UUIDv4 session ID and the observed `atomm://renderer` Origin, rejects an all-zero pin, and caps each deadline at eight seconds. These checks run before opening a socket. It does not perform DNS lookup, parity/account or cloud setup, runtime queries, startup POSTs, retries, or fallback commands. The observed shared-worker session key uses a fresh UUIDv4 for a new independent connection; the operator supplies that value rather than letting the transport invent one. Success, refusal and timeout are all experimental outcomes. Local fake TLS/WebSocket server tests exercise the contract; they do not establish real-device compatibility or safety.

The separate Unix verification tool `verification/src/qualification/identity_qualification.rs` reads one private JSON configuration file (regular file, permission bits no broader than `0600`, at most 16 KiB). It requires `ip` as a literal address, `port`, a 64-character hex `leaf_sha256`, `origin`, `session_id`, and `connect_timeout_ms`, `io_timeout_ms`, `overall_timeout_ms`. It derives the current Unix-millisecond timestamp and uses one transaction ID. The optional absolute `raw_output_path` is preflighted by creating a private temporary file **before** networking; a matching or nonzero-code device reply is written there and atomically linked to a new `0600` destination without overwriting an existing path. The temporary file is removed on failure or timeout. Standard output contains only a JSON outcome, machine type and firmware when successful, and a raw-output saved/failed status. A storage failure does not hide a successful or device-error network outcome. Errors and storage warnings are category-only on standard error. No device address, session ID, certificate pin, serial, or raw reply is printed.

Example shape, with placeholders that must be replaced in a private file:

```json
{
  "ip": "192.0.2.1",
  "port": 28900,
  "leaf_sha256": "<64 hexadecimal characters from the chosen endpoint leaf certificate>",
  "origin": "atomm://renderer",
  "session_id": "<fresh UUIDv4 for this independent session>",
  "connect_timeout_ms": 2000,
  "io_timeout_ms": 2000,
  "overall_timeout_ms": 8000,
  "raw_output_path": "/absolute/private/path/identity-response.json"
}
```

Run it only with an owned, explicitly configured endpoint: `cargo run -p lasercraft-verification --bin identity_qualification -- /absolute/private/path/config.json`. Omit `raw_output_path` to retain no full reply. A GUI or routine adapter must not invoke this qualification path implicitly.

Library/API references: [rustls certificate-verifier contract](https://docs.rs/rustls/0.23.45/rustls/client/danger/trait.ServerCertVerifier.html), [rustls TLS 1.2 signature verifier](https://docs.rs/rustls/0.23.45/rustls/crypto/fn.verify_tls12_signature.html), and [Tungstenite WebSocket limits](https://docs.rs/tungstenite/0.30.0/tungstenite/protocol/struct.WebSocketConfig.html).

## Offline paired upload qualification

`transport::upload_session::upload_synthetic_guest_local` composes the upload
reducer, pinned instruction/file pair and pending-write owner against loopback
fake peers. It admits only the explicit synthetic guest profile with empty
returned token, verifies fresh expected identity before opening the file role,
and keeps the instruction role for abort acknowledgement when cancelling file
work. Cancellation is latched before file setup and can interrupt its handshake.
Reducer retirement discards pending writes before further socket work.

Completion is explicitly transfer-only or configuration acknowledgement. Neither
means machine readiness, physical start or successful cutting. No ambiguous
operation is retried. Bounded framing and a whole-call watchdog limit peer work;
the conservative 25 ms per-I/O-call watchdog may retire slow peers. Errors retain
uncertain outcomes rather than implying a remote stop. Fake TLS tests reconstruct
and inspect an actual ZIP with an independent bulk-frame parser. This is offline
qualification, not a production GUI/CLI/MCP upload path: file heartbeat behavior,
real admission and physical lifecycle still require further evidence.

## Discovered physical devices — 24 October 2026

The normal device picker supports M1 Ultra first-use enrollment. The 20 W
(head code 3 or 16) and 10 W (head code 15) modules are supported alike: Studio
1.9.36 uses one G-code, one set of offsets and one set of limits for both. A job
runs only while the module read at connection is still fitted. Discovery does not report the
module, so its power is read from the device at each connection and then pinned
for that connection. UDP
names, serials and firmware remain unverified metadata. Selecting a new physical
endpoint performs a bounded TLS certificate observation (3-second connect/I/O,
5-second overall deadline) whose verifier deliberately rejects the certificate:
it cannot complete TLS or send WebSocket/application data. The native review
shows the endpoint and observed SHA-256 fingerprint; **Trust and connect** accepts
an opaque, single-use 60-second review ticket bound to discovery generation and
connection epoch. No caller can replace the ticket's endpoint or pin.

Acceptance configures the existing fixed-credential guest profile and opens a
new, exactly pinned connection. Its normal TLS signature and model/power/firmware
checks remain mandatory. Discovery serials are not authenticated identity fields.
After successful admission, guest trust is saved in the application SQLite store.
A bounded list of at most 16 endpoints retains certificate pin, timezone and
expected model/power/firmware; no credentials or operation authority are stored.
An immediate transaction reads, validates and updates the list, preserving pins
even across concurrent app sessions. The last selected device is restored on
ordinary startup. Synthetic runs and firmware recovery bypass this restoration.
Selecting either a matching configured endpoint or an older saved endpoint uses
its retained pin; a mismatch never silently enrolls a replacement certificate.
Unreadable storage fails closed, and failed persistence is visible as a warning.
Endpoint migration and explicit certificate replacement are not automatic.
This flow grants neither simulator authority nor physical processing admission.

Discovery rows remain visible until a new search replaces them. They represent
search results, not a live connectivity claim. Generation and connection-epoch
checks still reject obsolete selections; the actual pinned connection establishes
current availability. A new search invalidates pending certificate review.
