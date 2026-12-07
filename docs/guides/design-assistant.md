# Design assistant: describe it and Claude draws it

Lasercraft has no AI built in and needs no account or API key. Instead, the
MCP client you already use (Claude Desktop, Claude Code or another MCP client)
talks to `lasercraft-mcp` on your computer, and that server draws in the
Lasercraft window you have open. You describe a design; the assistant draws
it, looks at a picture of it, fixes what is wrong and groups the result. You
check it and process it as usual: the assistant can't start the laser.

## Connect

Build the server once:

```sh
cargo build --release --bin lasercraft-mcp
```

`--attach` connects to the running Lasercraft app, and finds it again after you
restart the app. Start Lasercraft before asking for a design. With more than
one Lasercraft window open, use `--socket PATH` instead (`lasercraft-cli
session list` shows the paths).

**Claude Desktop.** Open Settings, Developer, Edit Config, and add the server to
`claude_desktop_config.json`, using the full path to your checkout. Then restart
Claude Desktop.

```json
{
  "mcpServers": {
    "lasercraft": {
      "command": "/home/you/lasercraft/target/release/lasercraft-mcp",
      "args": ["--attach"]
    }
  }
}
```

**Claude Code.**

```sh
claude mcp add lasercraft -- /home/you/lasercraft/target/release/lasercraft-mcp --attach
```

## Ask for a design

Use the server's **design** prompt: in Claude Desktop pick it from the
Lasercraft connector's prompts (the **+** menu); in Claude Code type
`/mcp__lasercraft__design`. Give a description and, if you like, a rough
width and height in millimetres and the material. The prompt tells the
assistant the bed size, how to draw and how to check its work. You can also
just ask in your own words.

Examples:

- "A fox head outline with my name, Ric, engraved under it, about 80 mm wide,
  cut from 3 mm plywood."
- "A round coaster 90 mm across with a scored compass rose."
- "A luggage tag with a QR code for https://example.com and my initials."
- "A 60 × 40 × 30 mm finger-joint box with a star engraved on the lid."
- "Move the text 5 mm lower and make the outline a cut."

The assistant draws outlines as SVG for freeform art, adds text, codes, boxes,
puzzles and tags with Lasercraft's own tools, sets each part to Cut, Score or
Engrave (Fill), and shows itself a picture of the bed (Cut red, Score blue,
Fill black, 10 mm grid). Every change is one undo step in the app, so Undo
works as usual. When it is done, check the design, choose the material and
process it as you would any other.
