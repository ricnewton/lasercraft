# Studio parity captures, 8 December 2026

Each `<name>.xs` was built by `lab/studio-parity/make_xs.py` in
[lasercraft-research](https://github.com/ricnewton/lasercraft-research) from the spec of the same
name, opened in xTool Studio 1.9.11 (lab VM, M1 Ultra profile, not connected, Unknown material) and
processed with Distance 3 mm. `<name>.gcode` is the job text Studio wrote to its preview task folder
(`1-laser_gcode.txt`, line endings normalised). `tests/studio_parity.rs` opens each project and
expects Lasercraft's job text to be byte-identical.
