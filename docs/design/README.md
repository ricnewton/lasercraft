# Lasercraft design

This page is the map. It shows how the parts of Lasercraft fit together, how a
design becomes a job on the laser, and the patterns the code uses throughout.
The feature notes in this folder go deeper on one feature each, and the
[architecture](../architecture/) folder covers the engine, automation, testing
and coding standards.

## The parts

Lasercraft is one Cargo workspace. The desktop app, the CLI and the MCP server
share one library. The libraries below it know nothing about GPUI, so tests,
the CLI and MCP drive the same code as the window.

```mermaid
graph TD
    app["lasercraft (bin)<br/>GPUI desktop app<br/>src/main.rs + src/*_ui.rs"]
    cli["lasercraft-cli / lasercraft-mcp<br/>src/bin"]
    lib["lasercraft (lib)<br/>session, controller, device, automation"]
    ui["lasercraft-ui-model<br/>panel layout, objects tree,<br/>text view models"]
    xtool["lasercraft-xtool<br/>M1 Ultra protocol, codecs,<br/>TLS/WebSocket transport"]
    plan["lasercraft-plan<br/>processing, vector ordering,<br/>raster scans, frames, job archive"]
    model["lasercraft-model<br/>document, geometry, text,<br/>SVG/PNG/PDF/DXF import, .lcraft"]
    sim["lasercraft-simulator<br/>an M1 Ultra over TLS/WebSocket<br/>and UDP discovery"]
    ver["lasercraft-verification<br/>engine harness, journeys,<br/>fixtures, qualification tools"]
    fork["lasercraft-gpui-linux<br/>GPUI Linux fork<br/>(verified clipboard, XInput2)"]

    app --> lib
    app --> ui
    app --> fork
    cli --> lib
    lib --> ui
    lib --> xtool
    lib --> plan
    lib --> model
    ui --> xtool
    ui --> plan
    ui --> model
    xtool --> plan
    xtool --> model
    plan --> model
    ver --> lib
    ver --> sim
    sim -. desktop feature .-> fork
```

| Crate | Owns | Never does |
| --- | --- | --- |
| `lasercraft-model` | The `Document`: shapes, groups, layers, sheets, processing settings, text, assets; geometry and curves; import (SVG, PNG/JPEG/WebP, PDF, DXF, xTool `.xs`); the `.lcraft` project file; resource limits | I/O with the laser, GPUI |
| `lasercraft-plan` | Turning a document into a job: processing compilation, vector ordering, raster scans, foil, framing plans, estimates, the planar job and its task archive | Sockets, UI |
| `lasercraft-xtool` | The M1 Ultra wire protocol: discovery, TLS pinning, WebSocket and HTTP channels, uploads, frames, settings, firmware, device snapshots | Documents or editing |
| `lasercraft-ui-model` | GPUI-free view models (panels, docks, object rows, text drawer) so layout rules have plain unit tests | Rendering |
| `lasercraft` (lib) | The session engine (`SessionHandle`), the document controller and its typed commands, the `Machine` trait and `DeviceService`, automation (CLI and MCP actions), material library | Rendering |
| `lasercraft` (bin) | The GPUI window: `Studio` and one `*_ui.rs` module per area of the screen | Business rules that the CLI or MCP would also need |
| `lasercraft-simulator` | A stand-in laser that speaks the same protocol, with an operator API for faults and head readings | Claims about real hardware it has not been checked against |
| `lasercraft-verification` | The in-memory engine harness, end-to-end journeys, example generators, attended qualification tools | Shipping code |

## One engine, three front ends

The app owns one session. The window, `lasercraft-cli` and `lasercraft-mcp`
all go through `SessionHandle`, so a rule enforced there holds everywhere. The
CLI and MCP attach to the running app over its local socket (`--socket`) and
share its document and connection. Without a socket they run a standalone
session with a new document and no device. Attached clients can prepare and
upload, but only the person at the window and the laser can review, arm and
start a job.

```mermaid
graph LR
    subgraph app["Lasercraft app process"]
        studio["Studio<br/>(GPUI window)"]
        handle["SessionHandle"]
        server["socket server<br/>src/session/server.rs"]
        subgraph services["session services"]
            doc["Document<br/>controller, history,<br/>sheets, projects"]
            job["Job<br/>prepare, frame, upload,<br/>Distance, marking"]
            dev["Device<br/>discovery, connection,<br/>settings, firmware"]
            libsvc["Library<br/>preferences,<br/>materials"]
        end
        machine["Machine trait<br/>DeviceService"]
    end
    cli["lasercraft-cli"] --> server
    mcp["lasercraft-mcp<br/>(Claude and other agents)"] --> server
    server --> handle
    studio --> handle
    handle --> doc
    handle --> job
    handle --> dev
    handle --> libsvc
    job --> machine
    dev --> machine
    machine --> xtool["lasercraft-xtool<br/>transport"]
    xtool --> laser["xTool M1 Ultra"]
    xtool -.-> simulator["lasercraft-simulator"]
```

The services and their locks are described in [engine](../architecture/engine.md).
The CLI and MCP surface is in [automation](../architecture/automation.md).

## How an edit flows

Every change to a design is a typed command (`src/command.rs`). The controller
validates it against the current revision and either commits a new document
revision with one undo step, or refuses it and changes nothing. The window
never edits the document itself. It reads published snapshots and re-renders
when they change.

```mermaid
sequenceDiagram
    participant U as User
    participant S as Studio (GPUI)
    participant H as SessionHandle
    participant C as Controller
    participant W as watch channels
    U->>S: drag, click or type
    S->>S: draft state while the gesture runs
    S->>H: submit_edit(command, expected revision)
    H->>C: execute(CommandRequest)
    alt valid for this revision
        C->>C: new Document revision, history step
        C-->>H: Ok(result)
        H->>W: publish EditorSnapshot
        W-->>S: wake, render the new revision
    else stale or invalid
        C-->>H: Err(code, message)
        H-->>S: LiveReply { ok: false }
        S->>S: keep the design, show the message
    end
```

- **Revisions guard every request.** A request names the revision and
  selection epoch it was built from. If the design moved on, the request is
  refused rather than applied to something the user did not see.
- **Drafts stay in the window.** A drag or a half-typed number is editor
  state. It becomes one command, and so one undo step, when it is committed.
- **Snapshots, not polling.** The window subscribes to `EditorSnapshot`,
  `JobSnapshot`, the device snapshot and discovery. A 100 ms clock runs only
  while something animates.
- **Replies are uniform.** Every action returns a `LiveReply` with either a
  result or a stable error code and message, built by `automation::live_reply`.

## From design to laser

Process turns the design into a job, shows exactly what will run, and only then
sends it. Each stage is bound to the document revision, setup and connection
it was made from. A change anywhere invalidates the candidate, and the user
prepares again.

```mermaid
flowchart LR
    D["Document<br/>revision N"] --> V{"validate<br/>limits, bed,<br/>operations"}
    V -->|refused| R["message,<br/>nothing sent"]
    V --> P["lasercraft-plan<br/>compile processing<br/>order vectors<br/>scan rasters<br/>foil passes"]
    P --> J["PlanarJob<br/>G-code + context"]
    J --> A["task archive<br/>describe.json +<br/>laser or hot pen task"]
    A --> PV["preview<br/>exact path, estimate"]
    PV --> RV{"review<br/>Distance, setup,<br/>connection still current?"}
    RV -->|changed| D
    RV --> UP["upload over TLS<br/>to the pinned device"]
    UP --> ST["Start on the laser<br/>(attended)"]
```

The candidate records its fingerprint (G-code SHA-256), the setup it used (Distance,
accessories, material, translation, and for foil the pen calibration read
from the laser) and the connection epoch. `accept_preparation` in the window
checks all of these before Start is offered. See
[upload attempts](../architecture/upload-attempts.md) and
[offline acceptance](offline-acceptance.md).

## Connection lifecycle

```mermaid
stateDiagram-v2
    [*] --> Unconfigured
    Unconfigured --> Disconnected: choose a device<br/>(discovery or IP)
    Disconnected --> Connecting: Connect
    Connecting --> Connected: TLS pin matches,<br/>identity read
    Connecting --> Failed: refused, timeout,<br/>pin mismatch
    Connected --> Disconnecting: Disconnect
    Connected --> Failed: link lost
    Disconnecting --> Disconnected
    Failed --> Connecting: retry
    Failed --> Disconnected: give up
```

Each connection has an epoch. Anything prepared against one epoch (a job, a
frame, a settings read, a placement) is refused on the next. Physical actions
(frame, upload, Start, jog, home, Distance) are separate commands, each with
its own preflight, and none of them retries itself after a timeout. A timeout
after a write is an unknown outcome until the device says otherwise. The rules
are in [device transport](../protocol/device-transport.md) and the
[framing](framing.md) note.

## The window

![The editor: menus and project tabs on top, the tool rail and Objects panel on the left, the bed in the middle, properties and Process on the right](../images/editor.png)

`Studio` (in `src/main.rs`) holds the window state. Each area of the screen is
its own module with an `impl Studio` block: the module owns the rendering and
event handling for that area. Child modules see the parent's private items, so
a module only marks as `pub(super)` the methods that other areas call.

| Area | Modules |
| --- | --- |
| Top bar, menus, tabs | `topbar_ui`, `menubar_ui`, `project_tabs_ui`, `sheet_tabs_ui`, `palette_ui`, `shortcuts_ui`, `actions_ui` |
| Canvas | `bed_view_ui`, `canvas_input_ui`, `canvas_gesture_ui`, `canvas_pan_ui`, `drawing_ui`, `primitive_ui`, `selection_ui`, `selection_toolbar_ui`, `snapping_ui`, `path_edit_ui`, `pen_ui`, `measure_ui`, `notice_ui` |
| Arrange and edit | `transform_ui`, `transform_edit_ui`, `placement_ui`, `array_ui`, `crop_ui`, `trim_ui`, `path_ops_ui`, `nesting_ui`, `trace_ui`, `clipboard_ui`, `length_field_ui` |
| Panels | `inspector_ui`, `objects_ui`, `object_tree_ui`, `object_state_ui`, `layers_ui`, `history_ui`, `panels_ui`, `toolbars_ui` |
| Text and generators | `text_creation_ui`, `text_editing_ui`, `text_toolbar_ui`, `code_ui`, `generator_ui` |
| Processing settings | `processing_edit_ui`, `processing_settings_ui`, `processing_clipboard_ui`, `cut_options_ui`, `fill_options_ui`, `fill_ui`, `foil_ui`, `bitmap_ui`, `material_browser_ui`, `material_ui`, `material_thumbnail_ui`, `material_test_ui`, `recipe_ui` |
| Preview and process | `preview_ui`, `planning_ui`, `prepared_preview_ui`, `process_scrub_ui`, `process_flow_ui`, `process_page_ui`, `ordinary_process_ui`, `ordinary_process_estimate_ui`, `upload_ui`, `upload_details_ui`, `local_upload_ui`, `local_frame_ui`, `framing_ui`, `framing_panel` |
| Device | `device_connection_ui` (with `firmware`), `device_actions_ui`, `manual_setup_ui`, `jog_ui`, `automatic_distance_ui` |
| Bed photo and marking | `bed_photo_ui`, `corners_ui`, `marking_ui`, `marking_window_ui` |
| Files | `file_actions_ui`, `file_dialog_ui`, `templates_ui`, `recovery_ui` |

Window tests (`src/ui_tests.rs`) drive the real window headlessly with GPUI's
test platform, and many of them drive it against the simulator. They find
controls by `debug_selector`.

## Patterns used throughout

- **Limits are constants next to the data they bound**, such as `MAX_SHAPES`
  (100,000 objects), `MAX_POINTS` (262,144 points per path), `MAX_SVG_BYTES`
  (64 MiB), `MAX_PIXELS` (64 megapixels) and `MAX_PLANAR_JOB_BYTES` (256 MiB).
  Tests and error messages use the constants. `benches/stress.rs` grows designs
  until each limit or a 10 s budget is reached.
- **Index once per operation.** `DocumentIndex` (`crates/model/src/index.rs`)
  maps ids to positions, groups and parents. Code builds one per operation
  instead of scanning the shape list per id. `processing_settings` and output
  lists are kept sorted by shape id for binary search, and `validate()` checks
  that.
- **Errors have stable codes.** Each error type implements `ErrorCode`. The
  code goes to the CLI, MCP and tests, and the message goes to people. See
  [error handling](../architecture/error-handling.md).
- **Locks never poison.** The engine uses `parking_lot`. A panic is a bug that
  closes the affected service, not a state to recover from.
- **The simulator is the default device.** Tests, journeys and development use
  it. A real laser is only used in attended sessions with a checklist.

## How it is tested

```mermaid
graph TD
    unit["unit tests<br/>in each crate"] --> pr
    engine["engine harness<br/>in-memory network,<br/>manual clock"] --> pr
    window["window tests<br/>GPUI test platform<br/>+ simulator"] --> pr
    it["integration tests<br/>tests/ (one it binary)"] --> pr
    pr["every pull request<br/>fmt, Clippy, full isolated suite"]
    pr --> nightly["nightly<br/>soaks, smoke journeys,<br/>fuzzing, benchmarks, cargo deny"]
    nightly --> weekly["weekly<br/>coverage"]
    nightly --> platforms["Windows and macOS<br/>build and unit suites"]
```

`./check.sh` runs what the pull request job runs. See
[testing](../architecture/testing.md) for the lanes and what needs real sockets.

## Feature notes

| Note | Covers |
| --- | --- |
| [Canvas selection](canvas-selection.md), [align and distribute](align-distribute.md), [object tree](object-tree.md), [objects panel](objects-panel.md), [singleton groups](singleton-groups.md) | Selecting and arranging |
| [Multi-sheet designs](multi-sheet-designs.md), [layer ordering](layer-ordering.md), [group processing settings](group-processing-settings.md), [processing clipboard](processing-clipboard.md), [output](output.md) | Organising a design for processing |
| [SVG hierarchy](svg-hierarchy.md), [SVG export](svg-export.md), [reflected artwork](reflected-artwork.md), [retained arcs](retained-arcs.md), [retained artwork rotation](retained-artwork-rotation.md), [canonical vector sampling](canonical-vector-sampling.md), [line authoring](line-authoring-contract.md), [display units](display-units.md) | Geometry and import/export |
| [Automatic vector ordering](automatic-vector-ordering.md), [stable processing order](stable-processing-order.md), [processing repeat](processing-repeat.md), [processing elapsed observation](processing-elapsed-observation.md), [planar accessories](planar-accessories.md) | Planning and running jobs |
| [Framing](framing.md), [framing panel](framing-panel.md), [framing regions and ordering](framing-regions-and-ordering.md), [placement evidence](placement-evidence.md), [automatic Distance](automatic-distance-device.md), [device home](device-home.md) | Placement on the bed |
| [Mark area](mark-area.md), [mark area continuity](mark-area-continuity.md) | Marking on a bed photo |
| [Offline acceptance](offline-acceptance.md), [practical cutter qualification](practical-cutter-qualification.md), [post-MVP workflows](post-mvp-workflows.md) | Requirements and acceptance |
| [specs/](specs/), [prototypes/](prototypes/) | Behavioural specifications and UI prototypes |
