# JOB-013 raster preprocessing fixture

Original input is the public [UI-019 PNG](../UI-019/opaque-asymmetric.png). `derived.png` is its observed native preprocessing output; `observed.json` contains every decoded grayscale value and sanitized source/config/manifest fields. No device/account IDs, absolute private paths, vendor setup templates or full machine file are included.

Reproduce with `python3 analyze-preprocessing.py --raw-dir /tmp` when the restricted host aliases `JOB013-{capture-raw,parse-raw,gate-raw,cv-result-raw,complete,manifest}.json` and `JOB013-{origin,derived}.png` are available. This reads retained artifacts only; it never evaluates Studio code or invokes preprocessing. Python/Pillow are required. Output is deterministic for the retained inputs and recorded Pillow version.

The initial parser guard failed on captured physicalextent10.000002×7.500006. A separately reviewed resume-only recovery checked existing state, then resumed the existing queue; no export/parser retry occurred. One bitmapCv call and one manifest preparation completed; no motion generation. See the research report for pins, limitations and interpolation comparisons.
