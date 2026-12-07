# JOB-006 mixed open curves

`mixed-curved-score-cut.json` independently normalizes the single offline Studio native result. It retains every vector XY point and explicit S/F, without vendor machine head/tail templates. Raw prepared inputs and the full native file stay private. Scope/limits and numeric interpretation are documented in the research note.

With the pinned private evidence files in a directory, reproduce host-only:

```sh
python3 tests/fixtures/specs/draft/fixtures/JOB-006/analyze_oracle.py /tmp
```

The script uses Python's standard library, reads evidence files, and rewrites the normalized JSON alongside itself. It makes no application/network/native call. `t=k/256` is a fixture-specific parameter fit; nearest-even comparisons describe measured agreement and discrepancies, not a proved native quantizer. The emitted correspondence maxima are numerical stationary-point calculations; the separate curvature/vertex perturbation bounds provide conservative error bounds.
