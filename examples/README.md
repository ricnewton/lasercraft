# Examples

Open any of these in Lasercraft with **File › Open**. Each is a single
`.lcraft` project laid out on a 300 × 300 mm sheet of 3 mm plywood.

| Project | What it shows |
| --- | --- |
| [Night sky coaster box](night-sky-coaster-box.lcraft) | Four engraved coasters and a finger-jointed box to keep them in. Box generator, Booleans, circular arrays and curved text. The same scene opens with `--demo`. |
| [Desk tidy](desk-tidy.lcraft) | An open tray and a pen pot from the box generator, with engraved labels on their fronts. |
| [Winter ornaments](winter-ornaments.lcraft) | Three snowflakes and a bauble with hanging loops. Each snowflake is one arm repeated six times and welded into a single cut outline. |
| [Guest Wi-Fi sign](guest-wifi-sign.lcraft) | A plaque with a QR code that joins the network, the network name and password, and screw holes. |
| [Mountain jigsaw](mountain-jigsaw.lcraft) | A 24-piece puzzle from the puzzle generator, with an engraved mountain scene. |

Every project uses three layers that run in order: **Engrave**, then **Score**,
then **Cut**, so parts are marked before they drop out. The power and speed are
starting points for 3 mm plywood, not tested recipes. Run a material test grid
on your own stock first, and check the stock thickness before cutting the boxes.

## Regenerating

The examples are built in code through the same actions the editor uses, in
[`verification/src/examples/`](../verification/src/examples/). After changing
the app or the artwork, regenerate them, and check that the tracked files match:

```sh
cargo run -p lasercraft-verification --bin generate_examples
cargo run -p lasercraft-verification --bin generate_examples -- --check
```
