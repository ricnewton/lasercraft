# Workshop organiser — object tree study

Open `object-tree-study.lcraft` in Lasercraft. Three sheets contain 360 named
shapes and 144 groups in total. Each sheet has eight assemblies interleaved with
loose spacers, four levels of nested detail, Cut outlines, Engrave patterns and
Score references. The shapes stay inside the 300 × 300 mm workspace.

This is an editing stress example, not a dimensionally qualified box. All Output
is off. Review material, stock thickness, joint design, kerf, cut order and settings
before making a fabrication project from it. The three sheets deliberately use
the same geometry and software-default profiles, rather than inventing tested
material recipes.

Try expanding assemblies, selecting a nested child, F2 to rename, and right-click
for Move up/down, Move into group, Move out of group, or Delete. Enter applies a
name; Escape cancels. Undo restores document edits. Names persist when
saving, duplicating and copying objects. Canvas visibility remains session-only.

Regenerate/check deterministically:

```sh
cargo run --locked -p lasercraft-verification --bin object-tree-example
cargo run --locked -p lasercraft-verification --bin object-tree-example -- --check
```
