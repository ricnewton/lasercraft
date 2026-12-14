# Documentation

Open work, bugs and feature status live in
[GitHub Issues](https://github.com/ricnewton/lasercraft/issues) and the project
board, not in these documents. Start with [AGENTS.md](../AGENTS.md) for build,
test and layering rules.

| Folder | What it holds |
| --- | --- |
| [architecture/](architecture/) | How the code is built: the October [development architecture](architecture/development.md) proposal (historical; the [design overview](design/README.md) describes the code as it is), [coding standards](architecture/coding-standards.md), [error handling](architecture/error-handling.md), [testing](architecture/testing.md), [engine](architecture/engine.md), [CLI](architecture/cli.md) and [automation (MCP)](architecture/automation.md). |
| [guides/](guides/) | How to use the app: the [design assistant](guides/design-assistant.md) (describe it and Claude draws it over MCP), [installing a release](guides/install.md) and [releasing a version](guides/releasing.md). |
| [design/](design/) | How the app is designed: start with the [design overview](design/README.md) (crates, engine and front ends, edit flow, design to laser, connection lifecycle, window modules, patterns and testing, with diagrams). Then the feature design notes (framing, mark area, sheets, alignment, SVG import and more), [offline acceptance requirements](design/offline-acceptance.md), behavioural [specifications](design/specs/) ([approved](design/specs/approved/), [draft](design/specs/draft/), [template](design/specs/template.md)) and UI [prototypes](design/prototypes/). |
| [protocol/](protocol/) | The xTool M1 Ultra protocol: [device transport](protocol/device-transport.md), [firmware recovery](protocol/firmware-recovery.md) and the [simulator contract and corpora](protocol/simulator/README.md). |
| [adr/](adr/) | Architecture decision records. |
| [plan/](plan/) | The [next-phase plan](plan/next-phase-plan-2026-12.md) and the UI framework review. |
| [evidence-index.md](evidence-index.md) | Index of the archived run evidence from the October 2026 campaigns, now in the private [lasercraft-evidence](https://github.com/ricnewton/lasercraft-evidence) repository. |

`docs/working-documents/` is ignored by Git and holds local notes. Promote stable
conclusions into the folders above rather than linking to a private note.

Reverse-engineering scripts (`lab/`), the `device-service` userspace prototype
and the Studio reference VM tooling live in the private
[lasercraft-research](https://github.com/ricnewton/lasercraft-research) repository; `lab/...` paths in
research and protocol notes refer to it.

Raw vendor artifacts, packet captures, credentials and VM images stay outside this
repository.
