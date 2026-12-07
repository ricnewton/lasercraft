# JOB017 manual-distance raster envelope

Sanitized numeric evidence for one ordinary Manual Distance 10 mm / repeat-2 raster observation. `config.json` retains physical/native dimensions and settings; `observed.json` contains all numeric pass records and envelope hashes, without vendor template bytes or private identifiers. The identical derived image is reused from JOB013.

```
python3 tests/fixtures/specs/draft/fixtures/JOB-017/compare-envelope.py --output /tmp/job017-comparison.json
```

Both 792-record passes match a source-only scan candidate with a Z rapid after the first overscan XY. Optional `--gcode` verifies private retained full-file bytes/hash. This confirms the bounded fixture, not arbitrary native template parity or hardware behavior. See report.

The committed `comparison.json` includes optional `--gcode` full-file fields from the private retained artifact. The default command reproduces all common fields; add the retained G-code argument to reproduce those optional fields too.
