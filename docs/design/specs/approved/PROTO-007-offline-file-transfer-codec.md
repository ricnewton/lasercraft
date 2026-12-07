# PROTO-007: Offline file-transfer codec

10 October 2026. Based solely on PROTO-007 static transfer research; firmware acceptance remains unknown. This is a separate BE24 codec. Existing instruction-envelope inspection, JSON APIs and caps remain unchanged. No transport, upload/config/abort/Start operation, MD5 handshake or progress interpretation is included.

## Public interface

New `file_transfer` module only:

- `RangeRequest { channel: u8, offset: u64, window_size: u32 }`.
- `PacketSize::new(bytes: usize) -> Result<PacketSize, FileTransferError>`; immutable admitted payload size, `bytes()` accessor.
- `decode_range_request(frame: &[u8], expected_channel: u8) -> Result<RangeRequest, FileTransferError>`.
- `decode_data_frame(frame: &[u8], expected_channel: u8) -> Result<DataPacket<'_>, FileTransferError>`; `DataPacket { channel, offset, data: &[u8] }`, borrowed payload and no raw-payload Debug.
- `encode_data_frame(channel: u8, offset: u64, data: &[u8], packet_size: PacketSize) -> Result<Vec<u8>, FileTransferError>`; at most one bounded packet allocation.
- `range_chunks(file: &[u8], request: RangeRequest, packet_size: PacketSize) -> Result<RangeChunks<'_>, FileTransferError>`; iterator without raw-file Debug yielding borrowed `DataPacket`s, no vector of encoded frames or whole-file copy.
- `FileTransferError` is a small typed enum implementing Display/Error with fixed messages and no caller payload/path.

Root exports the module; this lane does not edit existing modules. Reuse crate-private `checksum::crc16_arc` and `job_archive::MAX_ARCHIVE_BYTES` (17 MiB).

## Bytes and checksum policy

Complete frame prefix is 10 bytes: magic `BA BE` at 0..2, unsigned BE24 body length at 2..5, kind/flag at 5, BE16 body CRC at 6..8, BE16 header CRC at 8..10. Low seven kind bits must be 33. Header CRC-16/ARC always covers bytes 0..8 (initial/xorout zero, reflected polynomial A001). Exact declared length is required; reject truncation and trailing bytes. With high flag clear, validate body CRC. With high flag set, do not check body CRC: a nonzero stored field is accepted, consistent with the flag semantics. Our encoder emits canonical A1 with zero body CRC. This is checksum detection, not authenticity.

Range body is exactly 10 bytes: subtype 01, nonzero channel, BE40 offset, BE24 window. Data body is subtype 81, nonzero channel, BE40 offset and remaining raw bytes. No JSON interpretation, padding, sequence number, per-chunk digest or end marker. Reject unexpected subtype/channel and one-byte heartbeat bodies. Data payload must be nonempty; one/two-byte payloads are admitted without padding.

Representable maxima are offset `2^40-1`, window/body length `2^24-1`. Public constructed requests are checked before iteration. Parsing reads these unsigned fields exactly. Encoding and data decoding check the inclusive last byte: offset + payload length - 1 <= 2^40-1. A one-byte payload at maximum offset is valid.

## Explicit local bounds and range behavior

Admitted packet payload is 1..=1,048,576 bytes, a local bound reflecting the static configured size, not a firmware guarantee. Full data frame admission is capped at 1,048,593 bytes (10 prefix + 7 data header + payload), before CRC traversal. Range frames larger than 20 bytes reject immediately. File slices are capped at the existing 17 MiB archive bound. Both limits remain independent of the old instruction cap and the representable BE24 limit.

For a valid request: offset greater than file length rejects; offset equal to EOF yields no chunks. Zero window yields no chunks. A requested window beyond EOF is clipped to remaining file bytes with checked arithmetic. Chunks use absolute byte offsets, at most the admitted payload size, and preserve channel. Repeated windows produce identical chunks and do not alter state. No inferred peer acknowledgement/backpressure or cancellation behavior belongs to this module.

## Independent synthetic verification

Test published byte offsets with independently built request/data vectors and a separate test CRC implementation, standard CRC check, 1 MiB body length `10 00 07`, maximum offset/window, channel rejection, malformed magic/kind/subtype/length, header/body checksum corruption and disabled-CRC nonzero-field acceptance. Test packet-size zero/oversize, EOF/zero windows, oversized windows, short final payloads, repeated requests and checked end-offset rejection. Build an original synthetic single-laser archive with our pure builder, split disjoint requested windows, encode/decode packets and reconstruct bytes exactly; no saved vendor output or device involvement.

## Implementation and verification

Pure implementation: [file_transfer.rs](../../../../src/file_transfer.rs). Independent synthetic fixtures: [file_transfer.rs tests](../../../../tests/file_transfer.rs). Six focused tests and strict library/test Clippy passed on 10 October 2026. No hardware acceptance or transport integration is established by these checks.
