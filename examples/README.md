# Examples

## Projects to open in Lasercraft

[Hexagon bubbles](projects/hexagon-bubbles/README.md) is a small mixed-operation
example: eight engraved 0.5 mm rings and a native hexagon cut. All artwork uses
editable native shapes, with Engrave Outline selected for the circles.
An editable SVG, native single-line Score comparison and filled-bubble reference
are included.

Store reusable artwork under `projects/<design>/`: a short README, `.lcraft`
project(s), and SVG exchange copies. These are tracked source assets and survive
`git clean` once committed. Use **Save As** for experiments.

## Regeneration

Development and verification programs live in the separate
[`lasercraft-verification` workspace package](../verification/README.md).
Regenerate/check the sample projects without a simulator or device connection:

```sh
cargo run -p lasercraft-verification --bin generate_sample_projects
cargo run -p lasercraft-verification --bin generate_sample_projects -- --check
```

Builds, temporary projects, captures and run logs belong in `target/`. Do not keep
the only copy of reusable artwork there. Historical
verification evidence is archived in the private lasercraft-evidence repository
([index](../docs/evidence-index.md)); new run evidence is kept as CI artefacts,
not committed. Firmware/reference archives and local agent configuration are
separate resources, not disposable build output.
