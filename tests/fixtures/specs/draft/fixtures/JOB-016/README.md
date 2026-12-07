# JOB016 resize discriminator

`input.png` is independently authored opaque 2 × 2 equal-RGB grayscale. `derived.png` is the retained output of one offline bitmapCv call; no motion output is part of this packet. Numeric ordinary settings/configuration are in `config.json`.

Run from the repository root:

```
python3 tests/fixtures/specs/draft/fixtures/JOB-016/compare-resize.py --output /tmp/job016-public-comparison.json
```

The helper computes candidates solely from source pixels. Revised vertical-border fraction retention plus horizontal-drop4 fits all 3,600 output bytes; the other revised variant has seven differences. `original-candidate-mismatches.json` retains all coordinates for the earlier 133/128 mismatches. See the research report for qualification and limits. Public files omit account/device/project identifiers and private paths.

Cross-fixture reproduction against the published original UI019 source and JOB013 output:

```
python3 tests/fixtures/specs/draft/fixtures/JOB-016/compare-resize.py --origin tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png --derived tests/fixtures/specs/draft/fixtures/JOB-013/derived.png --output /tmp/job016-job013-comparison.json
```

Both revised variants produce zero differences on that fixture.
