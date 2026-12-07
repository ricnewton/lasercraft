# JOB018 opaque RGB upscale

Authored `input.png`, retained native `derived.png`, and source-only `compare-color.py`. No vendor source/template or private project identity is included.

```
python3 tests/fixtures/specs/draft/fixtures/JOB-018/compare-color.py --actual tests/fixtures/specs/draft/fixtures/JOB-018/derived.png --output /tmp/job018-full-comparison.json
```

Default output reproduces `comparison.json` exactly and omits repetitive mismatch arrays. Add `--include-mismatches` to retain every differing coordinate. It reports eight full-byte exact candidates, all per-channel-resize first and swapped BT601 nearest. Decimal/q14/q15/q16 and half-up/even are unresolved. Next-discriminator JSON contains predictions only, not actual results. See research for limits.

`observed-config.json` retains exact saved/reopened/capture/gate/input/output hashes and normalized settings. `next-discriminator-input.png` and `make-next-discriminator.py` are authored **unobserved** proposals; four pure-center signatures distinguish the eight current labels. They are not a native result or scheduled call.
