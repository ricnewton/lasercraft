# Editable starters

Original SVG artwork for the offline Templates picker. Dimensions are millimetres.
The picker inserts into the current document through guarded SVG import, retaining
existing artwork and grouping the addition into one undo step. Ungroup to edit
individual operations. All imported paths start as Score; material selection and
processing remain explicit. These are starting layouts, not qualified fabrication
plans or copies of the owner's gift projects.

- Place mat: 280 × 180 mm rounded outline with an inset and utensil decoration.
- Coasters: four 90 mm circles with inset rings.
- Gift tags: three 45 × 69 mm tags with 5 mm holes.
- Glue-up box: 100 × 80 mm base/lid, 30 mm walls, nominal 3 mm stock;
  100 mm front/back and 74 mm sides. Walls sit on the base; lid is loose.
  Recheck thickness and fit before fabrication.

PNG thumbnails are rendered from each SVG with resvg at 118 × 85 px, avoiding inconsistent
native SVG thumbnail rendering. Regenerate after changing the artwork:

```sh
cargo xtask render-previews
```

The catalogue and descriptions live in `crates/plan/src/templates.rs`. Preview
bytes are cached by the native picker; artwork always imports from the SVG source.
