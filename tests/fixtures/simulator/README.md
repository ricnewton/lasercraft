# Studio simulator toolpath regression

`studio-shapes-and-curves.zip` is the exact archive received by the independent
simulator during the owner's 15 October 2026 trial of the original
`assets/test-artwork/01-shapes-and-curves.svg` artwork. Source:
`target/simulator/rust-1202243-1792092361/last-transfer.bin`.

Archive SHA-256: `28633fdbf3b79566428bb7f4f68a29ba5ef52df7116b34bb653c6938b3850109`.
It contains only `describe.json` and `1-laser_gcode.txt` (111,929 bytes,
6,174 lines). No credentials or machine profiles are included.

The previous parser refused it at line 4,029 due to its 4,000-segment cap. Use
these received bytes as independent regression evidence for full decoding,
timing, paged operator geometry and progressive drawing. This does not establish
physical motion or material results.
