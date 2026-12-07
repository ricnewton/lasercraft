# JOB-012 retained text motion fixture

`text-score-native.json` is normalized evidence for the one-source UI-018 Score/pass2 offline native generation. It includes every emitted XY pathpoint, but omits machine setup/templates and full vendor glyph outlines.

Reproduce with `python3 tests/fixtures/specs/draft/fixtures/JOB-012/analyze-text-oracle.py --input /tmp/JOB-007-text-input.json --gcode /tmp/LOCAL-JOB-007-TEXT-gcode.txt` using privately retained artifacts. Input/output hashes are embedded. Diagnostics use independent Bernstein evaluation and explicitly sampled distance/length limits; they are not a general compiler contract. See the research note for consumed parse/preparation recovery provenance.
