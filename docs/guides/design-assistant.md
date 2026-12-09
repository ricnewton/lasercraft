# Design assistant: describe it and Claude draws it

Lasercraft has no AI built in and needs no account or API key. Instead, the
MCP client you already use (Claude Desktop, Claude Code or another MCP client)
talks to `lasercraft-mcp` on your computer, and that server draws in the
Lasercraft window you have open. You describe a design; the assistant draws
it, looks at a picture of it, fixes what is wrong and groups the result. It
can also send the design to the laser for you, but only you can start the
laser: the job waits for the Start button on the machine.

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

## Sending a design to the laser

Ask "send it to the laser" and the assistant calls `send_to_laser` (or run
`lasercraft-cli process send`). The window does what Process and then Start
do when you press them: it prepares the job with the material, Distance and
settings you chose, runs the same checks (lid, drawer and other interlocks,
Distance, the design fitting on the bed), shows the job on its Process page and
sends it. The laser then waits: nothing moves or fires until you press the
Start button on the machine. If something is wrong, such as no Distance yet,
nothing is sent and the assistant gets the window's reason; `ui_state` shows
the send's stage (`preparing`, `sending`, `uploading`, `waiting_for_button`,
`working`, `finished`, `refused` or `outcome_unknown`), and `job_progress` follows the running job.
