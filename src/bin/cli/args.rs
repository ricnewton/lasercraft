use clap::{Arg, ArgMatches, Command, value_parser};
use lasercraft::command;
use serde_json::{Value, json};

const COMMANDS: &[(&str, &str, &str, &str)] = &[
    (
        "device",
        "home",
        "home_device",
        "Home the connected head through guarded motion; clears previous Distance",
    ),
    (
        "process",
        "set-ordering",
        "set_processing_ordering",
        "Choose Document order, manual layer/priority, or explicit Auto inner-first/nearby ordering",
    ),
    (
        "layer",
        "list",
        "list_layers",
        "Show the cut list: layers in the order the job runs them, with Output and settings",
    ),
    (
        "layer",
        "assign",
        "set_targets_layer",
        "Put objects on a layer (colour 1-16) so they take its settings",
    ),
    (
        "layer",
        "set",
        "set_layer",
        "Turn a layer's Output on or off or change its settings",
    ),
    (
        "layer",
        "move",
        "move_layer",
        "Move a layer to another place in the cut list",
    ),
    (
        "process",
        "context",
        "ordinary_process_context_status",
        "Inspect accepted ordinary Process selection and Distance revisions",
    ),
    (
        "process",
        "set-context",
        "set_ordinary_process_context",
        "Set guarded Process context, including an explicit offline Auto routing start",
    ),
    (
        "process",
        "set-distance",
        "set_preparation_distance",
        "Set explicit preparation Distance against its exact revision",
    ),
    (
        "frame",
        "summary",
        "frame_candidate_summary",
        "Inspect the current guarded frame candidate without preparing",
    ),
    (
        "frame",
        "discard",
        "discard_frame_candidate",
        "Discard an exact staged frame; active attempts require Stop or Cancel",
    ),
    (
        "frame",
        "prepare-regions",
        "prepare_observed_regional_frame_candidate",
        "Prepare output-enabled Auto regions or One frame from a retained position",
    ),
    (
        "frame",
        "program",
        "get_frame_candidate_program",
        "Inspect exact prepared frame regions and program",
    ),
    (
        "process",
        "set-vector-operation",
        "set_targets_vector_operation",
        "Choose Score, Engrave or Cut for selected vector shapes",
    ),
    (
        "object",
        "set-state",
        "set_object_state",
        "Hide or show, lock or unlock objects; hidden objects are not output",
    ),
    (
        "object",
        "select-same",
        "select_same",
        "Select shapes with the same kind, operation or settings",
    ),
    (
        "object",
        "delete-duplicates",
        "delete_duplicates",
        "Delete shapes that repeat another shape at the same place",
    ),
    (
        "process",
        "patch-fill-settings",
        "patch_targets_fill_settings",
        "Edit selected Engrave profiles with a guarded sparse patch",
    ),
    (
        "device",
        "firmware-download-and-update",
        "firmware_download_and_update",
        "Download verified firmware and update the expected connected simulator",
    ),
    (
        "device",
        "firmware-status",
        "firmware_status",
        "Inspect firmware download and update state",
    ),
    (
        "device",
        "firmware-check",
        "firmware_check",
        "Check the official M1 Ultra firmware catalogue",
    ),
    (
        "device",
        "firmware-download",
        "firmware_download",
        "Download and verify the checked firmware package",
    ),
    (
        "device",
        "firmware-update",
        "firmware_update",
        "Update the connected simulator using expected_connection_epoch",
    ),
    (
        "device",
        "firmware-cancel",
        "firmware_cancel",
        "Cancel firmware work without assuming an interrupted installation failed",
    ),
    (
        "device",
        "firmware-probe",
        "firmware_probe",
        "Read the outcome of the exact firmware attempt",
    ),
    (
        "device",
        "firmware-accept-identity",
        "firmware_accept_identity",
        "Accept the observed target identity for the exact firmware attempt",
    ),
    (
        "object",
        "copy-settings",
        "copy_processing_settings",
        "Copy identical active Score/Cut profiles and Output to this application's processing clipboard",
    ),
    (
        "object",
        "paste-settings",
        "paste_processing_settings",
        "Paste processing settings with explicit targets and expected_clipboard_generation",
    ),
    (
        "object",
        "settings-clipboard",
        "processing_clipboard_status",
        "Inspect this application's processing clipboard generation and operation",
    ),
    (
        "process",
        "mark-area-open",
        "mark_area_open",
        "Open M1 vendor Mark Area",
    ),
    (
        "process",
        "mark-area-start",
        "mark_area_start",
        "Start one region capture",
    ),
    (
        "process",
        "mark-area-select-mode",
        "mark_area_select_mode",
        "Select capture mode before its first point",
    ),
    (
        "process",
        "mark-area-status",
        "mark_area_status",
        "Inspect Mark Area draft and wire state",
    ),
    (
        "process",
        "mark-area-undo",
        "mark_area_undo",
        "Undo one captured point",
    ),
    (
        "process",
        "mark-area-end",
        "mark_area_end",
        "Review one captured region",
    ),
    (
        "process",
        "mark-area-done",
        "mark_area_done",
        "Confirm reviewed regions",
    ),
    (
        "process",
        "mark-area-cancel",
        "mark_area_cancel",
        "Cancel or retire a Mark Area draft",
    ),
    (
        "process",
        "mark-area-select-region",
        "mark_area_select_region",
        "Select a reviewed region",
    ),
    (
        "process",
        "mark-area-delete-region",
        "mark_area_delete_region",
        "Delete a reviewed region",
    ),
    (
        "process",
        "mark-area-preview",
        "mark_area_preview",
        "Inspect a committed region",
    ),
    (
        "process",
        "mark-area-clear",
        "mark_area_clear",
        "Clear all committed regions under the expected overlay revision",
    ),
    (
        "process",
        "mark-area-delete",
        "mark_area_delete",
        "Delete a committed region",
    ),
    (
        "session",
        "show",
        "session",
        "Inspect the attached GUI session and revision",
    ),
    (
        "project",
        "rename",
        "rename_project",
        "Rename the current project",
    ),
    ("project", "show", "document", "Show the current document"),
    (
        "sheet",
        "list",
        "list_sheets",
        "List sheets in the current design",
    ),
    (
        "sheet",
        "add",
        "add_sheet",
        "Add a blank sheet with copied settings",
    ),
    (
        "sheet",
        "switch",
        "switch_sheet",
        "Activate a sheet by sheet_id",
    ),
    (
        "sheet",
        "rename",
        "rename_sheet",
        "Rename a sheet using sheet_id and name",
    ),
    (
        "sheet",
        "duplicate",
        "duplicate_sheet",
        "Duplicate a sheet by sheet_id",
    ),
    (
        "sheet",
        "move",
        "move_sheet",
        "Move a sheet to a zero-based destination_index",
    ),
    (
        "sheet",
        "delete",
        "delete_sheet",
        "Delete a sheet; populated sheets require confirm_populated",
    ),
    (
        "sheet",
        "restore",
        "recover_deleted_sheet",
        "Restore the last deleted sheet",
    ),
    ("project", "new", "new_document", "Create an empty document"),
    ("project", "open", "open_file", "Open a saved project"),
    ("project", "save", "save_file", "Save the current project"),
    (
        "project",
        "import",
        "import_design_file",
        "Import SVG, DXF, PDF or AI artwork",
    ),
    (
        "project",
        "import-bitmap",
        "import_bitmap_file",
        "Import a bitmap",
    ),
    (
        "project",
        "bed-photo",
        "import_bed_photo",
        "Show a photo of the bed under the artwork (a picture only, never cut)",
    ),
    (
        "project",
        "bed-markers",
        "add_bed_markers",
        "Add corner markers at the bed's corners for placing bed photos",
    ),
    (
        "project",
        "mark-bed-photo",
        "set_bed_photo",
        "Mark the bed photo's corners, or change its opacity or visibility",
    ),
    (
        "project",
        "clear-bed-photo",
        "clear_bed_photo",
        "Remove the bed photo",
    ),
    (
        "project",
        "export-svg",
        "export_svg_file",
        "Export artwork as SVG",
    ),
    (
        "project",
        "tabs",
        "list_projects",
        "List open projects and their dirty state",
    ),
    (
        "project",
        "switch",
        "switch_project",
        "Activate a project by document_id",
    ),
    (
        "project",
        "close",
        "close_project",
        "Close the active project with save/discard guards",
    ),
    (
        "object",
        "selection",
        "vector_state",
        "Inspect selection and its current epoch",
    ),
    (
        "object",
        "select",
        "select_targets",
        "Select document objects",
    ),
    (
        "object",
        "test-grid",
        "create_material_test_grid",
        "Add a material test grid of power, speed or passes cells with labels",
    ),
    (
        "object",
        "generate",
        "generate",
        "Add a finger-joint box, joint fit test, jigsaw puzzle or tag",
    ),
    (
        "object",
        "duplicate",
        "duplicate_targets",
        "Duplicate selected objects",
    ),
    (
        "object",
        "bounds",
        "set_targets_bounds",
        "Set document object bounds",
    ),
    ("object", "group", "group_targets", "Group selected objects"),
    ("object", "ungroup", "ungroup_targets", "Ungroup objects"),
    (
        "object",
        "delete",
        "delete_targets",
        "Delete document objects",
    ),
    (
        "object",
        "rename",
        "rename_object",
        "Rename a document object",
    ),
    (
        "object",
        "reparent",
        "move_objects",
        "Move objects in the hierarchy",
    ),
    (
        "object",
        "move",
        "translate_targets",
        "Move document objects",
    ),
    (
        "object",
        "flip",
        "flip_targets",
        "Flip selected objects horizontally or vertically around their shared center",
    ),
    (
        "object",
        "corner-radius",
        "set_corner_radius",
        "Set the corner radius and style of rectangles",
    ),
    (
        "object",
        "align",
        "align_targets",
        "Align objects by edge or centre to each other, the bed or a key object",
    ),
    (
        "object",
        "fit",
        "fit_targets_to_bed",
        "Scale objects as one block to fit the bed keeping their aspect, centred",
    ),
    (
        "object",
        "distribute",
        "distribute_targets",
        "Space objects evenly by equal gaps or equal centre distances",
    ),
    (
        "object",
        "nest",
        "nest_targets",
        "Pack objects into an area (default the bed), reporting any that do not fit",
    ),
    (
        "object",
        "combine",
        "combine_targets",
        "Combine closed shapes: union, subtract, intersect, exclude or remove_overlap",
    ),
    (
        "object",
        "make-compound",
        "make_compound",
        "Join closed shapes into one compound path; inner contours become holes",
    ),
    (
        "object",
        "release-compound",
        "release_compound",
        "Split compound paths into one path per contour",
    ),
    (
        "object",
        "make-clipping-mask",
        "make_clipping_mask",
        "Clip images and closed shapes to a closed shape; they burn only inside it",
    ),
    (
        "object",
        "release-clipping-mask",
        "release_clipping_mask",
        "Release a clipping mask, giving the objects back whole",
    ),
    (
        "object",
        "crop-bitmap",
        "crop_bitmap",
        "Crop an image to a pixel rectangle and an optional ratio",
    ),
    (
        "object",
        "trim",
        "trim_at",
        "Remove the piece of a vector at a point between the places where it crosses others",
    ),
    (
        "object",
        "offset",
        "offset_targets",
        "Add an outward or inward offset path around shapes or text",
    ),
    (
        "object",
        "array",
        "array_targets",
        "Copy objects into a grid or round a circle",
    ),
    (
        "object",
        "rotate",
        "rotate_targets",
        "Rotate selected objects by degrees",
    ),
    (
        "object",
        "resize",
        "resize_targets",
        "Resize document objects",
    ),
    (
        "material",
        "show",
        "canvas_material_state",
        "Show the canvas material",
    ),
    (
        "material",
        "search",
        "search_materials",
        "Search the loaded material catalogue",
    ),
    (
        "material",
        "recipes",
        "material_recipes",
        "List material processing recipes",
    ),
    (
        "material",
        "apply",
        "apply_canvas_material",
        "Apply a reviewed canvas material",
    ),
    (
        "material",
        "my-recipes",
        "user_recipes",
        "List your saved and favourite recipes",
    ),
    (
        "material",
        "save-recipe",
        "save_user_recipe",
        "Save settings as your own recipe",
    ),
    (
        "material",
        "edit-recipe",
        "update_user_recipe",
        "Rename or change a saved recipe",
    ),
    (
        "material",
        "copy-recipe",
        "duplicate_user_recipe",
        "Duplicate a saved recipe",
    ),
    (
        "material",
        "delete-recipe",
        "delete_user_recipe",
        "Delete a saved recipe",
    ),
    (
        "material",
        "favourite",
        "set_recipe_favourite",
        "Star or unstar a recipe",
    ),
    (
        "material",
        "use-recipe",
        "apply_user_recipe",
        "Apply a saved recipe",
    ),
    (
        "material",
        "load",
        "load_material_catalogue",
        "Load a material catalogue",
    ),
    (
        "device",
        "discover",
        "discover_devices",
        "Search for network devices",
    ),
    (
        "device",
        "found",
        "device_discovery",
        "Show device search results",
    ),
    (
        "device",
        "select",
        "select_discovered_device",
        "Select a discovered device with search and connection guards",
    ),
    (
        "device",
        "trust",
        "trust_discovered_device",
        "Trust the live reviewed device certificate and connect",
    ),
    (
        "device",
        "show",
        "device_connection",
        "Show the attached device connection",
    ),
    (
        "device",
        "connect",
        "connect_device",
        "Connect using the session's configured device",
    ),
    (
        "device",
        "disconnect",
        "disconnect_device",
        "Disconnect the session's device",
    ),
    (
        "device",
        "identity",
        "device_identity",
        "Show cached device identity",
    ),
    (
        "device",
        "status",
        "device_runtime",
        "Show cached device status",
    ),
    (
        "device",
        "settings",
        "device_settings",
        "Show cached device settings",
    ),
    (
        "device",
        "refresh-settings",
        "refresh_device_settings",
        "Read settings from the expected connected device",
    ),
    (
        "device",
        "set-setting",
        "set_device_setting",
        "Write one reviewed Cut, Engrave or purifier timeout setting on the expected connection",
    ),
    (
        "device",
        "refresh-identity",
        "refresh_device_identity",
        "Request one identity refresh",
    ),
    (
        "device",
        "refresh-status",
        "refresh_device_runtime",
        "Request one status refresh",
    ),
    (
        "process",
        "send",
        "send_to_laser",
        "Process the open design in the window and send it; the laser waits for its Start button",
    ),
    (
        "process",
        "prepare",
        "prepare_ordinary_process",
        "Prepare the ordinary Process candidate",
    ),
    (
        "process",
        "again",
        "prepare_ordinary_process_again",
        "Prepare a fresh review from the unchanged terminal job",
    ),
    (
        "process",
        "estimate",
        "ordinary_process_estimate_status",
        "Show the current time estimate",
    ),
    (
        "process",
        "upload",
        "begin_upload",
        "Upload a reviewed candidate; physical Start is separate",
    ),
    (
        "process",
        "status",
        "processing_status",
        "Show processing state",
    ),
    (
        "process",
        "progress",
        "job_progress",
        "Show how far the running job is along its toolpath",
    ),
    (
        "process",
        "times",
        "job_time_history",
        "Show estimated and actual times of recent jobs",
    ),
    (
        "process",
        "command",
        "processing_command",
        "Issue a guarded processing command",
    ),
    (
        "process",
        "cancel-upload",
        "cancel_upload",
        "Cancel the identified upload attempt",
    ),
    ("history", "undo", "undo", "Undo one document edit"),
    ("history", "redo", "redo", "Redo one document edit"),
    ("history", "list", "undo_history", "List the undo history"),
    (
        "history",
        "go",
        "set_history_position",
        "Undo or redo to a step of the undo history",
    ),
];

fn json_arg() -> Arg {
    Arg::new("arguments")
        .value_name("JSON")
        .help("Action arguments as a JSON object")
}

fn action_arg() -> Arg {
    Arg::new("action")
        .required(true)
        .hide_possible_values(true)
        .value_parser(
            command::specs()
                .iter()
                .map(|spec| spec.name.as_str())
                .collect::<Vec<_>>(),
        )
}

const LIVE_GUARD_HELP: &str = "With --socket, omitted expected_connection_epoch, expected_selection_epoch,\nexpected_selection_revision and expected_preparation_revision default to the\nsession's current values; pass them to guard against changes you have not seen.\nDocument edits still need --expected-document-id and --expected-revision;\nevery reply's session.revision is the next one. Wrong arguments list every\nmissing or unknown field with an example; see 'api schema ACTION'.";

const CUT_RECIPE: &str = "Cut one shape on the attached machine (each edit takes --socket PATH\n--expected-document-id ID --expected-revision N from the previous reply's session):\n  lasercraft-cli session list                      # socket_path\n  lasercraft-cli --socket PATH session show        # document_id, revision\n  ... object add rectangle --x 10 --y 10 --width 20 --height 20          # result.id\n  ... process set-vector-operation '{\"targets\":[{\"kind\":\"shape\",\"id\":ID}],\"operation\":\"cut\"}'\n  ... process set-context '{\"selection\":{\"accessory_policy\":\"source_recommended\",\"material\":{\"kind\":\"unknown_without_detail\"},\"placement\":{\"kind\":\"document_coordinates\"}}}'\n  ... process set-distance '{\"value_mm\":MEASURED_MM}'\n  ... process prepare                              # result.candidate.candidate_id\n  ... process upload '{\"candidate_id\":\"CANDIDATE\",\"completion_policy\":\"configure\"}'\nThe upload only configures the job: press Start on the machine to cut.";

fn is_file_action(action: &str) -> bool {
    matches!(
        action,
        "open_file"
            | "save_file"
            | "import_design_file"
            | "import_bitmap_file"
            | "import_bed_photo"
            | "export_svg_file"
            | "load_material_catalogue"
    )
}

pub fn cli() -> Command {
    let mut root = Command::new("lasercraft-cli")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Create artwork and control the running Lasercraft app")
        .after_help("Examples:\n  lasercraft-cli session list\n  lasercraft-cli --socket PATH project show\n  lasercraft-cli project open design.lcraft\n\nUse 'lasercraft-cli <command> --help' for subcommands; 'process --help' shows\nhow to cut one shape. Commands return JSON. Use 'api stream' for a persistent standalone document.")
        .arg(Arg::new("socket").long("socket").value_name("PATH").global(true).help("Attach to this GUI session; never fall back to standalone"))
        .arg(Arg::new("expected-document-id").long("expected-document-id").value_name("ID").global(true).help_heading("Session guards").help("Document identity required for attached edits"))
        .arg(Arg::new("expected-revision").long("expected-revision").value_name("N").global(true).value_parser(value_parser!(u64)).help_heading("Session guards").help("Document revision required for attached edits"))
        .arg(Arg::new("discard-document-id").long("discard-document-id").value_name("ID").global(true).help_heading("Session guards").help("Confirm replacement of this dirty document"));
    for (group, about) in [
        ("session", "Find and inspect running GUI sessions"),
        ("project", "Create, open, save and import projects"),
        ("sheet", "Manage sheets within one design"),
        ("object", "Create and edit artwork objects"),
        ("layer", "List, order and edit layers (the cut list)"),
        ("material", "Find and apply material settings"),
        ("device", "Inspect and manage the attached connection"),
        ("process", "Prepare, upload and monitor processing"),
        ("frame", "Prepare and inspect guarded framing"),
        ("history", "Undo and redo document edits"),
    ] {
        let mut command = Command::new(group)
            .about(about)
            .subcommand_required(group != "session");
        if group == "process" {
            command = command.after_help(CUT_RECIPE);
        }
        for &(_, name, action, help) in COMMANDS.iter().filter(|entry| entry.0 == group) {
            let attached = command::spec(action).is_some_and(|spec| spec.hints.attached);
            let mut leaf = Command::new(name).about(help).after_help(if action == "set_device_setting" {
                "Requires --socket and JSON with setting and integer value; expected_connection_epoch defaults to the current one.\nSettings: cut_level or engrave_level (0..4), purifier_timeout (1..600 seconds). No document guards or standalone fallback."
            } else if action == "set_processing_ordering" {
                "JSON: {\"ordering\":\"auto_contained_nearby\"}. Also document_order or stable_layer_priority.\nAttached edits require --socket, --expected-document-id and --expected-revision.\nAuto requires a separate explicit routing start in process set-context; it never falls back to another order."
            } else if action == "set_ordinary_process_context" {
                "Requires --socket, --expected-document-id and --expected-revision. JSON includes selection; expected_selection_revision defaults to the current one.\nFor Auto add selection.routing_start={\"kind\":\"offline_emitted\",\"x_um\":15000,\"y_um\":15000}.\nCoordinates are integer micrometres in emitted/output space, each -1000000000..1000000000. This is a routing heuristic, not an emitted move or live position authority. observed_head is unsupported.\nselection also requires accessory_policy, material and placement. Read process context for accepted revisions; process prepare never uploads or starts."
            } else if attached {
                "Requires --socket. Reads and mutations use the same controller as the GUI.\nAttached document edits require --expected-document-id and --expected-revision.\nOmitted connection, selection and preparation guards default to the current values."
            } else {
                "Without --socket, this invocation owns a new standalone document.\nUse --socket for the running GUI, or api stream for a persistent standalone session.\nAttached edits require --expected-document-id and --expected-revision."
            });
            leaf = if action == "rename_project" {
                leaf.arg(Arg::new("name").value_name("NAME").required(true))
            } else if is_file_action(action) {
                leaf.arg(Arg::new("path").value_name("PATH").required(true))
            } else if matches!(
                action,
                "set_device_setting"
                    | "set_processing_ordering"
                    | "set_ordinary_process_context"
                    | "set_preparation_distance"
                    | "prepare_observed_regional_frame_candidate"
                    | "get_frame_candidate_program"
                    | "discard_frame_candidate"
            ) {
                leaf.arg(json_arg().required(true))
            } else {
                leaf.arg(json_arg())
            };
            command = command.subcommand(leaf);
        }
        if group == "session" {
            command = command
                .subcommand(Command::new("list").about("List GUI sessions and socket paths"));
        }
        if group == "object" {
            let rectangle = Command::new("rectangle")
                .about("Create a rectangle in millimetres")
                .arg(
                    Arg::new("x")
                        .long("x")
                        .value_name("MM")
                        .help("Left position in millimetres")
                        .default_value("0")
                        .value_parser(value_parser!(f64))
                        .allow_hyphen_values(true),
                )
                .arg(
                    Arg::new("y")
                        .long("y")
                        .value_name("MM")
                        .help("Top position in millimetres")
                        .default_value("0")
                        .value_parser(value_parser!(f64))
                        .allow_hyphen_values(true),
                )
                .arg(
                    Arg::new("width")
                        .long("width")
                        .value_name("MM")
                        .help("Width in millimetres")
                        .required(true)
                        .value_parser(value_parser!(f64))
                        .allow_hyphen_values(true),
                )
                .arg(
                    Arg::new("height")
                        .long("height")
                        .value_name("MM")
                        .help("Height in millimetres")
                        .required(true)
                        .value_parser(value_parser!(f64))
                        .allow_hyphen_values(true),
                )
                .arg(
                    Arg::new("corner-radius")
                        .long("corner-radius")
                        .value_name("MM")
                        .help("Corner radius in millimetres")
                        .default_value("0")
                        .value_parser(value_parser!(f64)),
                )
                .arg(
                    Arg::new("corner-style")
                        .long("corner-style")
                        .help("Corner style")
                        .default_value("round")
                        .value_parser(["round", "inverted_round", "chamfer"]),
                )
                .arg(
                    Arg::new("selection-epoch")
                        .long("selection-epoch")
                        .value_name("N")
                        .value_parser(value_parser!(u64))
                        .help("Expected selection epoch (object selection); with --socket defaults to the current one"),
                );
            command = command.subcommand(
                Command::new("add")
                    .about("Create artwork")
                    .subcommand_required(true)
                    .subcommand(rectangle),
            );
        }
        root = root.subcommand(command);
    }
    root = root.subcommand(Command::new("api").about("Use the full JSON automation interface")
        .subcommand_required(true)
        .subcommand(Command::new("actions").about("List every action with a minimal example of its arguments"))
        .subcommand(Command::new("schema").about("Print one action's argument schema, guards and example")
            .arg(action_arg()))
        .subcommand(Command::new("call").about("Call one controller action")
            .arg(action_arg())
            .arg(json_arg())
            .after_help(LIVE_GUARD_HELP))
        .subcommand(Command::new("stream").about("Read JSON commands from stdin; retain one document")
            .after_help("One command and reply per line. Records contain action, arguments and any document guards.\nStandalone streams have no device profile; --socket streams attach to the GUI.")));
    // Compatibility for existing CLI/MCP evidence drivers. Hidden from ordinary help.
    for action in command::specs().iter().map(|spec| spec.name.as_str()) {
        if action != "session" {
            root = root.subcommand(Command::new(action).hide(true).arg(json_arg()));
        }
    }
    root.subcommand(Command::new("sessions").hide(true))
        .subcommand(Command::new("stream").hide(true))
}

pub enum Operation {
    Sessions,
    Actions,
    Schema(String),
    Stream,
    Action { name: String, arguments: Value },
}

pub fn operation(matches: &ArgMatches) -> Result<Operation, serde_json::Error> {
    let (group, sub) = matches
        .subcommand()
        .expect("caller handles help-only invocation");
    if group == "sessions" || (group == "session" && sub.subcommand_name() == Some("list")) {
        return Ok(Operation::Sessions);
    }
    if group == "stream" || (group == "api" && sub.subcommand_name() == Some("stream")) {
        return Ok(Operation::Stream);
    }
    if group == "api" && sub.subcommand_name() == Some("actions") {
        return Ok(Operation::Actions);
    }
    if group == "api"
        && let Some(schema) = sub.subcommand_matches("schema")
    {
        let name = schema.get_one::<String>("action").unwrap().clone();
        return Ok(Operation::Schema(name));
    }
    let (name, leaf) = if group == "api" {
        let leaf = sub.subcommand_matches("call").unwrap();
        (leaf.get_one::<String>("action").unwrap().clone(), leaf)
    } else if group == "object" && sub.subcommand_name() == Some("add") {
        let leaf = sub
            .subcommand_matches("add")
            .unwrap()
            .subcommand_matches("rectangle")
            .unwrap();
        let mut arguments = json!({"x":leaf.get_one::<f64>("x"),"y":leaf.get_one::<f64>("y"),"width":leaf.get_one::<f64>("width"),"height":leaf.get_one::<f64>("height"),
            "corners":{"radius":leaf.get_one::<f64>("corner-radius"),"style":leaf.get_one::<String>("corner-style")}});
        if let Some(epoch) = leaf.get_one::<u64>("selection-epoch") {
            arguments["expected_selection_epoch"] = json!(epoch);
        }
        return Ok(Operation::Action {
            name: "create_rectangle".into(),
            arguments,
        });
    } else if let Some((_, name, action, _)) = COMMANDS
        .iter()
        .find(|entry| entry.0 == group && sub.subcommand_name() == Some(entry.1))
    {
        ((*action).into(), sub.subcommand_matches(name).unwrap())
    } else {
        (group.into(), sub)
    };
    let arguments =
        if is_file_action(&name) && leaf.try_get_one::<String>("path").ok().flatten().is_some() {
            json!({"path":leaf.get_one::<String>("path").unwrap()})
        } else if name == "rename_project"
            && leaf.try_get_one::<String>("name").ok().flatten().is_some()
        {
            json!({"name": leaf.get_one::<String>("name").unwrap()})
        } else if let Some(raw) = leaf.try_get_one::<String>("arguments").ok().flatten() {
            serde_json::from_str(raw)?
        } else {
            Value::Null
        };
    Ok(Operation::Action { name, arguments })
}

#[cfg(test)]
mod device_setting_tests {
    use super::*;

    #[test]
    fn setting_command_preserves_exact_typed_arguments_for_shared_session() {
        let matches = cli()
            .try_get_matches_from([
                "lasercraft-cli",
                "--socket",
                "/owned/control.sock",
                "device",
                "set-setting",
                r#"{"expected_connection_epoch":7,"setting":"cut_level","value":2}"#,
            ])
            .unwrap();
        match operation(&matches).unwrap() {
            Operation::Action { name, arguments } => {
                assert_eq!(name, "set_device_setting");
                assert_eq!(
                    arguments,
                    json!({"expected_connection_epoch":7,"setting":"cut_level","value":2})
                );
            }
            _ => panic!("expected device setting action"),
        }
        let malformed = cli()
            .try_get_matches_from(["lasercraft-cli", "device", "set-setting", "{not-json}"])
            .unwrap();
        assert!(operation(&malformed).is_err());
    }
}

#[cfg(test)]
mod firmware_tests {
    use super::*;

    #[test]
    fn firmware_commands_preserve_epoch_and_attempt_binding() {
        for (command, action, arguments) in [
            (
                "firmware-download-and-update",
                "firmware_download_and_update",
                json!({"expected_connection_epoch":7}),
            ),
            (
                "firmware-update",
                "firmware_update",
                json!({"expected_connection_epoch":7}),
            ),
            (
                "firmware-probe",
                "firmware_probe",
                json!({"attempt_id":4,"profile_generation":2,"owner_token":3,"connection_epoch":7}),
            ),
            (
                "firmware-accept-identity",
                "firmware_accept_identity",
                json!({"attempt_id":4,"profile_generation":2,"owner_token":3,"connection_epoch":7}),
            ),
        ] {
            let raw = arguments.to_string();
            let matches = cli()
                .try_get_matches_from([
                    "lasercraft-cli",
                    "--socket",
                    "/owned/control.sock",
                    "device",
                    command,
                    &raw,
                ])
                .unwrap();
            match operation(&matches).unwrap() {
                Operation::Action {
                    name,
                    arguments: actual,
                } => {
                    assert_eq!(name, action);
                    assert_eq!(actual, arguments);
                    assert!(command::spec(&name).is_some_and(|spec| spec.hints.attached));
                }
                _ => panic!("expected firmware action"),
            }
        }
    }
}

#[cfg(test)]
mod registry_tests {
    use super::*;

    #[test]
    fn every_declared_grouped_action_is_reachable() {
        let command = cli();
        for &(group, name, action, _) in COMMANDS {
            let group_command = command
                .find_subcommand(group)
                .unwrap_or_else(|| panic!("missing CLI group {group} for {action}"));
            assert!(
                group_command.find_subcommand(name).is_some(),
                "missing CLI command {group} {name} for {action}"
            );
        }
    }

    #[test]
    fn object_state_preserves_shared_action_arguments() {
        let arguments = json!({"targets":["object-1"],"hidden":true});
        let raw = arguments.to_string();
        let matches = cli()
            .try_get_matches_from(["lasercraft-cli", "object", "set-state", &raw])
            .unwrap();
        match operation(&matches).unwrap() {
            Operation::Action {
                name,
                arguments: actual,
            } => {
                assert_eq!(name, "set_object_state");
                assert_eq!(actual, arguments);
            }
            _ => panic!("expected canvas action"),
        }
    }
}
