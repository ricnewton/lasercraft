# Examples

Open any of these in Lasercraft with **File › Open**. Each is a single
`.lcraft` project laid out on 300 × 300 mm sheets of 3 mm plywood.

| Project | What it shows |
| --- | --- |
| [Night sky coaster box](night-sky-coaster-box.lcraft) | Four engraved coasters and a finger-jointed box to keep them in. Box generator, Booleans, circular arrays and curved text. The same scene opens with `--demo`. |
| [Desk tidy](desk-tidy.lcraft) | An open tray and a pen pot from the box generator, with engraved labels on their fronts. |
| [Winter ornaments](winter-ornaments.lcraft) | Three snowflakes and a bauble with hanging loops. Each snowflake is one arm repeated six times and welded into a single cut outline. |
| [Guest Wi-Fi sign](guest-wifi-sign.lcraft) | A plaque with a QR code that joins the network, the network name and password, and screw holes. |
| [Mountain jigsaw](mountain-jigsaw.lcraft) | A 24-piece puzzle from the puzzle generator, with an engraved mountain scene. |
| [Shoe care box](shoe-care-box.lcraft) | A hinged valet box, 280 × 215 × 165 mm: walnut skins over finger-jointed birch cores, with a lined tray ledge and a lid. Ten tabs, one per sheet in cutting order (six birch, three walnut, then the hot foil pen monogram for the lid with its output off). |
| [Shoe care trays](shoe-care-trays.lcraft) | Three stacking trays that sit inside the shoe care box: a brush tray with notched racks and dividers, and jar and tin trays with slotted grids. Six birch tabs. |

The shoe care box and trays were designed in Lasercraft and cut with it on an
xTool M1 Ultra (issue [#5](https://github.com/ricnewton/lasercraft/issues/5)):
the box and the brush tray on 10 December 2026. The jar and tin trays were
then made 2 mm shallower, with stop tabs on their floors, so the lid clears
them. Every part is labelled with its name on an Info layer, for the glue-up:
the labels show on the canvas but never go to the laser. Each tab carries its
material and the recipes that cut it: birch (calipered at 2.98 mm) cut at
90 % and 6 mm/s, walnut at 90 % and 8 mm/s, scores at 50 % and 75 mm/s. The
0.20 mm kerf is built into the paths, so the kerf offset stays off. Cut birch
first, so the joint fit is proven before any walnut is cut.

The other five projects use three layers that run in order: **Engrave**, then
**Score**, then **Cut**, so parts are marked before they drop out. The power and speed are
starting points for 3 mm plywood, not tested recipes. Run a material test grid
on your own stock first, and check the stock thickness before cutting the boxes.

## Regenerating

The first five examples are built in code through the same actions the editor
uses, in [`verification/src/examples/`](../verification/src/examples/). The
shoe care projects were made in the app, so the generator only re-saves them
in the current format. It checks that every tab of every example reopens
unchanged and plans to a job. After changing the app or the artwork,
regenerate them, and check that the tracked files match:

```sh
cargo run -p lasercraft-verification --bin generate_examples
cargo run -p lasercraft-verification --bin generate_examples -- --check
```
