# Lasercraft CLI

The CLI uses Clap command/subcommand parsing. Root help shows command families; each group and leaf has its own --help. Help, invalid flags and malformed JSON are handled before opening a GUI connection. Commands retain JSON result output and the same typed controllers as GPUI/MCP.

```sh
cargo run --bin lasercraft-cli -- --help
lasercraft-cli session list
lasercraft-cli --socket PATH session show
lasercraft-cli project --help
lasercraft-cli object add rectangle --help
```

| Group | Purpose |
| --- | --- |
| session | List running GUI sockets; inspect the attached session |
| project | Show, create, rename, open, save, import SVG/bitmap, export SVG |
| object | Inspect selection; create a rectangle, select, duplicate, group, move, resize or delete |
| material | Inspect canvas material, search/load catalogue, list recipes and apply canvas material |
| device | Network discovery, guarded selection/connection, cached identity/status and explicit refreshes |
| process | Prepare, estimate, upload, inspect status and issue guarded commands |
| history | Undo/redo |
| api | Full controller action catalogue, JSON calls and persistent streams |

File commands accept a positional path. Rectangle creation accepts numeric --x/--y/--width/--height in millimetres and the required --selection-epoch. Other editing/material/process commands currently accept their controller JSON argument object; root help does not print the whole automation catalogue. `api actions` exposes every action, including actions without a friendly alias.

```sh
lasercraft-cli --socket PATH object selection
lasercraft-cli --socket PATH --expected-document-id ID --expected-revision 0 \
  object add rectangle --x 10 --y 20 --width 30 --height 40 --selection-epoch 0
lasercraft-cli --socket PATH --expected-document-id ID --expected-revision 1 \
  project save design.lcraft
lasercraft-cli --socket PATH --expected-document-id ID --expected-revision 2 \
  project rename "Shoe care box"
lasercraft-cli api actions
lasercraft-cli --socket PATH api call vector_state
```

Read the actual document ID, revision and selection epoch before editing; the example numbers are illustrative. CLI edits never infer guards or weaken controller refusals. Dirty document replacement also requires --discard-document-id. --socket explicitly attaches to that GUI and never falls back to a standalone document. Options can precede or follow the command. Attached-only commands refuse without --socket. Device refreshes remain explicit; processing upload does not synthesize physical Start.

Project rename changes the saved document title and tab caption, preserving its file path, artwork and selection. It is one undoable edit. MCP exposes the same guarded `rename_project` action. Save persists the title; Save As suggests a safe filename derived from it.

Without --socket, each invocation owns a new empty standalone document. Use a GUI attachment for normal multi-command editing, or `api stream` to retain one standalone document across JSON records:

```sh
printf '%s\n' '{"action":"add_rectangle","arguments":{"x":10,"y":20,"width":30,"height":40}}' \
  '{"action":"document"}' | lasercraft-cli api stream
```

Stream framing, strict JSON fields, per-record guards, replies and recovery remain unchanged. Old `sessions`, `stream`, `session` and raw action invocations remain supported but are hidden from normal help. No old parser is retained.

Parser reference: [Clap command API](https://docs.rs/clap/4.6.6/clap/struct.Command.html). The dependency is pinned to cached 4.6.6; no separately billed service is used.

## Network simulator

Start the independent instrument on the current LAN interface:

```sh
cargo run --bin lasercraft-simulator
# Or select an assigned interface explicitly:
cargo run --bin lasercraft-simulator -- --address 192.168.1.20
# Isolated local development:
cargo run --bin lasercraft-simulator -- --loopback
```

The launcher enables Studio V2 multicast/direct-IP discovery and WSS 28900, with a one-hour default lifetime and Ctrl+C shutdown. Python3 plus websockets/cryptography are required; the model stays an independent process. The operator API is loopback-only. Normal cargo run opens the app; Select device searches without loading a JSON profile. IP connection is a direct-search fallback. The new picker connects the known public-fixture simulator only; other discovered devices require the existing reviewed/pinned connection setup. It never silently accepts arbitrary certificates.

Attached CLI/MCP use the same search state and selection guards:

```sh
lasercraft-cli --socket PATH device show
lasercraft-cli --socket PATH device discover '{"expected_connection_epoch":0}'
lasercraft-cli --socket PATH device found
lasercraft-cli --socket PATH device select '{"candidate_id":"ID_FROM_SEARCH","expected_discovery_generation":1,"expected_connection_epoch":0}'
```

Use the observed epoch/generation and poll found until search completes. Search results expire after 30 seconds, connection changes invalidate selection, and the controller resolves the candidate endpoint internally. MCP exposes device_discovery, discover_devices and select_discovered_device with equivalent strict schemas. Existing device connect reconnects an already configured profile; disconnect revokes current simulator authority.
