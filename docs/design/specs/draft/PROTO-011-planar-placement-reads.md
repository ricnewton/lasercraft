# PROTO-011 — fixed planar placement reads

Draft implementation contract, 10 October 2026. Static descriptors are supported
by placement research.
Actual firmware reply fields, units, coordinate datum and physical calibration
are unqualified. This extends fixed offline framing, not device readiness.

Four fixed GETs use `/v1/peripheral/param` and the existing instruction envelope:

| Read | params.type | data |
|---|---|---|
| Installed head | workhead_ID | action=get |
| Absolute position | position | aix=all, datatype=absolute |
| Laser calibration 1 | crossred_Offset | action=get, offset="1", type=drivingLaser |
| Laser calibration 2 | crossred_Offset | action=get, offset="2", type=drivingLaser |

Timestamp/transaction-ID validation, bounded JSON, CRC/profile validation,
response schema/correlation, device errors and one-shot completion preserve the
existing identity/runtime exchange. No arbitrary route or request override.

Successful raw replies require explicit access and are omitted from diagnostic
formatting. Optional integer head fields and finite uppercase X/Y/Z position
fields remain unknown when absent or malformed. These are provisional projections,
not fitted-head, homing or millimetre claims. Calibration `data.value` is retained
as a bounded string; a strict local candidate parser admits exactly one finite
X/Y/Z ordinary signed decimal each, with adjacent axis fields or whitespace/comma separators. No exponents,
duplicates, missing axes or other text; cap 1024 UTF-8 bytes. This local grammar
must be compared with correlated observations before promotion. Raw successful
replies remain accessible when no candidate can be projected.

No zero/29 mm fallback, interpolation, clock, socket, retry, upload, movement,
measurement, UI action or readiness verdict is implemented by this codec.
Synthetic request bytes and response tests establish implementation behavior;
they do not prove firmware acceptance. Later retained-connection qualification
must bind reads to one owner and fresh expected identity, preserve uncertainty,
and keep raw evidence private while documenting bounded results.

## Retained transport qualification (2026-10-10)

`RetainedInstructionSession::read_placement` now implements one fixed sequence
on its admitted instruction owner: fresh expected identity, installed head,
absolute position, then the two laser calibration points. All five IDs and
timestamps are preflighted; one accepted-at deadline and unsolicited-event
budget span the bundle. Failure retires that owner and guards later identity,
runtime, idle polling and file-pair entry. Successful reads retain optional
projections and explicit raw evidence; they do not authorize physical actions.

`placement_reads_qualification` uses strict private guest input and a new
private output path. It drops the socket before publishing evidence. Linux
publication retains an anonymous 0600 inode and directory descriptor, preflights
procfs resolution, then atomically links that same inode without overwriting.
Other Unix platforms fail closed. Compact evidence has a conservative bounded
serialization expansion allowance; numeric-lexeme and large-string regressions
exercise raw evidence retention. Synthetic TLS peers establish fixed request
order, terminal failures, cancellation/deadlines and output races. Firmware
acceptance and physical coordinate meaning still require observations.

The 2026-10-10 correlated read observation confirms adjacent XYZ fields in two
calibration values. The candidate parser now admits that lexical boundary
without changing the meaning of the numbers. Position Z remains absent/unknown
when not returned, and calibration validity/units remain unqualified.
