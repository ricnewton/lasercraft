# JOB019 opaque equal-RGB downscale

Authored 13 × 11 `input.png`, retained native 6 × 5 L `derived.png`, normalized settings/provenance hashes and all thirty per-candidate residuals.

```
python3 tests/fixtures/specs/draft/fixtures/JOB-019/compare-downscale.py --actual tests/fixtures/specs/draft/fixtures/JOB-019/derived.png --output /tmp/job019-comparison.json
```

The committed JSON is exactly reproducible. Both JOB016 arithmetic variants fit; area/nearest/Pillow baselines fail. No native/vendor code or private identifiers are included. See report for qualification; this is not general RGB/downscale/alpha parity.
