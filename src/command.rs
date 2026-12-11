//! The one typed command set shared by the GUI, CLI and MCP adapters.
//!
//! A command travels as `{"action": "<name>", "arguments": {...}}`. Variant doc
//! comments are the MCP tool descriptions; argument types, their doc comments
//! and `schemars` attributes are the published input schemas.
use crate::automation::{ActionError, ActionResult};
use crate::composition::SelectionTarget;
use crate::model::{MAX_GROUPS, MAX_SHAPES, Point, ProcessSettings, ProcessingMode};
use crate::output::OutputScope;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::sync::OnceLock;

pub use crate::clipboard::{ClipboardGuard, PastePlacement};
pub use crate::marking::MarkingShape;
pub use crate::material_context::ApplyCanvasMaterial;

/// MCP tool annotations plus how adapters route and guard one command.
#[derive(Clone, Copy, Debug, Default)]
pub struct Hints {
    pub read_only: Option<bool>,
    pub destructive: Option<bool>,
    pub open_world: Option<bool>,
    pub idempotent: Option<bool>,
    /// Attached callers send the document identity and revision.
    pub guarded: bool,
    /// Replaces the document; a dirty one needs an explicit discard.
    pub replaces_document: bool,
    /// Only an attached GUI session can run it.
    pub attached: bool,
}

const fn hints(
    read_only: Option<bool>,
    destructive: Option<bool>,
    open_world: Option<bool>,
    idempotent: Option<bool>,
) -> Hints {
    Hints {
        read_only,
        destructive,
        open_world,
        idempotent,
        guarded: false,
        replaces_document: false,
        attached: false,
    }
}
const NONE: Hints = hints(None, None, None, None);
const READ: Hints = hints(Some(true), None, Some(false), Some(true));
const PEEK: Hints = hints(Some(true), None, Some(false), None);
const EDIT: Hints = hints(Some(false), Some(false), Some(false), Some(false));
const SET: Hints = hints(Some(false), Some(false), Some(false), Some(true));
const LOCAL: Hints = hints(Some(false), Some(false), Some(false), None);
const EXPORT: Hints = hints(Some(false), Some(true), Some(false), None);
const DELETE: Hints = hints(Some(false), Some(true), Some(false), Some(false));
const DEVICE: Hints = hints(Some(false), Some(false), Some(true), Some(false));
const DEVICE_DESTRUCTIVE: Hints = hints(Some(false), Some(true), Some(true), Some(false));
const REFRESH: Hints = hints(Some(false), None, Some(true), Some(false));

impl Hints {
    const fn guarded(self) -> Self {
        Self {
            guarded: true,
            ..self
        }
    }
    const fn replaces_document(self) -> Self {
        Self {
            replaces_document: true,
            ..self
        }
    }
    const fn attached(self) -> Self {
        Self {
            attached: true,
            ..self
        }
    }
    /// MCP `annotations`, or `None` when the tool declares none.
    pub fn annotations(&self) -> Option<Value> {
        let mut map = Map::new();
        for (key, value) in [
            ("readOnlyHint", self.read_only),
            ("destructiveHint", self.destructive),
            ("openWorldHint", self.open_world),
            ("idempotentHint", self.idempotent),
        ] {
            if let Some(value) = value {
                map.insert(key.into(), value.into());
            }
        }
        (!map.is_empty()).then_some(Value::Object(map))
    }
}

/// One command as published: name, description, argument schema and hints.
pub struct Spec {
    pub name: String,
    pub description: String,
    pub arguments: Value,
    pub hints: Hints,
}

macro_rules! commands {
    ($($(#[$meta:meta])* $variant:ident($args:ty) = $hints:expr,)+) => {
        /// One automation action with its typed arguments.
        #[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
        #[serde(
            tag = "action",
            content = "arguments",
            rename_all = "snake_case",
            deny_unknown_fields
        )]
        pub enum Command {
            $($(#[$meta])* $variant($args),)+
        }

        /// Variant positions, in declaration and schema order.
        enum Index {
            $($variant,)+
        }

        const HINTS: &[Hints] = &[$($hints,)+];

        impl Command {
            fn index(&self) -> usize {
                match self {
                    $(Self::$variant(_) => Index::$variant as usize,)+
                }
            }
        }
    };
}

/// Command names for standalone documents, or those needing an attached session.
pub fn names(attached: bool) -> Vec<&'static str> {
    specs()
        .iter()
        .filter(|spec| spec.hints.attached == attached)
        .map(|spec| spec.name.as_str())
        .collect()
}

/// Every published command, in declaration order.
pub fn specs() -> &'static [Spec] {
    static SPECS: OnceLock<Vec<Spec>> = OnceLock::new();
    SPECS.get_or_init(|| {
        let mut settings = schemars::generate::SchemaSettings::draft2020_12();
        settings.inline_subschemas = true;
        settings.meta_schema = None;
        let schema = settings.into_generator().into_root_schema_for::<Command>();
        let variants = schema
            .get("oneOf")
            .and_then(Value::as_array)
            .expect("Command is a oneOf of tagged variants");
        assert_eq!(variants.len(), HINTS.len());
        variants
            .iter()
            .zip(HINTS)
            .map(|(variant, hints)| Spec {
                name: variant["properties"]["action"]["const"]
                    .as_str()
                    .expect("variant action name")
                    .into(),
                description: variant["description"]
                    .as_str()
                    .unwrap_or_default()
                    .replace('\n', " "),
                arguments: variant["properties"]["arguments"].clone(),
                hints: *hints,
            })
            .collect()
    })
}

/// The published command with this action name.
pub fn spec(name: &str) -> Option<&'static Spec> {
    specs().iter().find(|spec| spec.name == name)
}

/// Guard arguments an attached adapter fills from the live session when the
/// caller omits them: the argument, the read-only action that reports it and
/// where in that result. Explicit values are always sent as given.
pub const LIVE_GUARDS: &[(&str, &str, &str)] = &[
    ("expected_connection_epoch", "device_connection", "/epoch"),
    (
        "expected_selection_epoch",
        "vector_state",
        "/vector_state/selection_epoch",
    ),
    (
        "expected_selection_revision",
        "ordinary_process_context_status",
        "/selection_revision",
    ),
    (
        "expected_preparation_revision",
        "ordinary_process_context_status",
        "/preparation_distance/revision",
    ),
];

impl Spec {
    /// The required arguments, in schema order.
    pub fn required(&self) -> impl Iterator<Item = &str> {
        self.arguments["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
    }
    /// A small valid `arguments` object with every required field.
    pub fn example(&self) -> Value {
        example(&self.arguments, "")
    }
}

/// The alternatives of a `oneOf`/`anyOf` schema, each merged with the fields
/// it shares with its siblings (a flattened enum next to plain fields).
fn variants(schema: &Value) -> Option<Vec<Value>> {
    let variants = schema.get("oneOf").or(schema.get("anyOf"))?.as_array()?;
    let Some(shared) = schema["properties"].as_object() else {
        return Some(variants.clone());
    };
    Some(
        variants
            .iter()
            .map(|variant| {
                let mut merged = variant.clone();
                for (key, property) in shared {
                    merged["properties"][key] = property.clone();
                }
                let required = schema["required"].as_array().into_iter().flatten();
                let own = variant["required"].as_array().into_iter().flatten();
                merged["required"] = required.chain(own).cloned().collect();
                if schema["unevaluatedProperties"] == false
                    || schema["additionalProperties"] == false
                {
                    merged["additionalProperties"] = false.into();
                }
                merged
            })
            .collect(),
    )
}

/// A placeholder value for a schema: constants, first choices, lower bounds
/// and strings named after their field.
fn example(schema: &Value, name: &str) -> Value {
    let bound = |key: &str| schema[key].as_f64();
    if let Some(value) = schema.get("const") {
        return value.clone();
    }
    if let Some(first) = schema["enum"].get(0) {
        return first.clone();
    }
    if let Some(variant) =
        variants(schema).and_then(|all| all.into_iter().find(|v| v["type"] != "null"))
    {
        return example(&variant, name);
    }
    let kind = match &schema["type"] {
        Value::Array(kinds) => kinds.iter().find(|kind| *kind != "null"),
        kind => Some(kind),
    }
    .and_then(Value::as_str)
    .unwrap_or("object");
    match kind {
        "object" => Value::Object(
            schema["required"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|key| (key.into(), example(&schema["properties"][key], key)))
                .collect(),
        ),
        "array" => {
            let count = schema["minItems"].as_u64().unwrap_or(1).max(1);
            match &schema["prefixItems"] {
                Value::Array(items) => items.iter().map(|item| example(item, name)).collect(),
                _ => (0..count)
                    .map(|_| example(&schema["items"], name))
                    .collect(),
            }
        }
        "integer" | "number" => {
            let low = bound("minimum").or(bound("exclusiveMinimum").map(|low| low + 1.0));
            let value = low
                .unwrap_or(1.0)
                .max(1.0)
                .min(bound("maximum").unwrap_or(f64::MAX));
            if kind == "integer" {
                json!(value as i64)
            } else {
                json!(value)
            }
        }
        "string"
            if schema["format"]
                .as_str()
                .is_some_and(|f| f.starts_with("ip")) =>
        {
            json!("192.168.1.10")
        }
        "string"
            if schema["pattern"]
                .as_str()
                .is_some_and(|p| p.contains("{64}")) =>
        {
            json!("0".repeat(64))
        }
        "string" => json!(name),
        "boolean" => json!(false),
        _ => Value::Null,
    }
}

/// Every missing, unknown or mistyped field of `value`, by its path.
fn problems(schema: &Value, value: &Value, path: &str, out: &mut Vec<String>) {
    if let Some(variants) = variants(schema) {
        let closest = variants
            .iter()
            .map(|variant| {
                let mut found = Vec::new();
                problems(variant, value, path, &mut found);
                found
            })
            .min_by_key(Vec::len)
            .unwrap_or_default();
        out.extend(closest);
        return;
    }
    let at = |path: &str| {
        if path.is_empty() {
            "arguments".into()
        } else {
            format!("`{path}`")
        }
    };
    let kinds: Vec<&str> = match &schema["type"] {
        Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
        Value::String(kind) => vec![kind],
        _ => Vec::new(),
    };
    let matches = |kind: &&str| match *kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        _ => value.is_null(),
    };
    if !kinds.is_empty() && !kinds.iter().any(matches) {
        out.push(format!("{} must be {}", at(path), kinds.join(" or ")));
        return;
    }
    let choices = schema
        .get("const")
        .map(|one| vec![one.clone()])
        .or_else(|| schema["enum"].as_array().cloned());
    if let Some(choices) = choices
        && !choices.contains(value)
    {
        let choices: Vec<String> = choices.iter().map(Value::to_string).collect();
        out.push(format!(
            "{} must be one of {}",
            at(path),
            choices.join(", ")
        ));
        return;
    }
    let child = |key: &str| {
        if path.is_empty() {
            key.into()
        } else {
            format!("{path}.{key}")
        }
    };
    if let Some(object) = value.as_object() {
        for key in schema["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !object.contains_key(key) {
                out.push(format!("missing `{}`", child(key)));
            }
        }
        for (key, item) in object {
            match schema["properties"].get(key) {
                Some(property) => problems(property, item, &child(key), out),
                None if schema["additionalProperties"] == false => {
                    out.push(format!("unknown `{}`", child(key)));
                }
                None => {}
            }
        }
    }
    if let Some(items) = value.as_array() {
        for (index, item) in items.iter().enumerate() {
            let item_schema = schema["prefixItems"].get(index).unwrap_or(&schema["items"]);
            problems(item_schema, item, &format!("{path}[{index}]"), out);
        }
    }
}

impl Command {
    /// Parse one action and its JSON object arguments; `null` arguments mean `{}`.
    pub fn parse(action: &str, arguments: Value) -> ActionResult<Self> {
        let Some(spec) = spec(action) else {
            return Err(ActionError::new(
                "unknown_action",
                format!("Unknown action: {action}"),
            ));
        };
        let arguments = match arguments {
            Value::Null => json!({}),
            Value::Object(_) => arguments,
            _ => {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Arguments must be a JSON object",
                ));
            }
        };
        serde_json::from_value(json!({"action": action, "arguments": &arguments})).map_err(
            |error| {
                let mut found = Vec::new();
                problems(&spec.arguments, &arguments, "", &mut found);
                if found.is_empty() {
                    found.push(error.to_string());
                }
                ActionError::new(
                    "invalid_arguments",
                    format!(
                        "Invalid arguments for {action}: {}. Example: {}. Full schema: lasercraft-cli api schema {action}",
                        found.join("; "),
                        spec.example()
                    ),
                )
            },
        )
    }
    pub fn spec(&self) -> &'static Spec {
        &specs()[self.index()]
    }
    pub fn name(&self) -> &'static str {
        &self.spec().name
    }
    pub fn hints(&self) -> Hints {
        HINTS[self.index()]
    }
    /// The JSON `arguments` object as it travels on the wire.
    pub fn arguments(&self) -> Value {
        serde_json::to_value(self).expect("commands serialize")["arguments"].take()
    }
    pub fn is_sheet(&self) -> bool {
        matches!(
            self,
            Self::ListSheets(_)
                | Self::AddSheet(_)
                | Self::SwitchSheet(_)
                | Self::RenameSheet(_)
                | Self::DuplicateSheet(_)
                | Self::MoveSheet(_)
                | Self::DeleteSheet(_)
                | Self::RecoverDeletedSheet(_)
        )
    }
    pub fn is_clipboard(&self) -> bool {
        matches!(
            self,
            Self::ClipboardGuard(_)
                | Self::CopyFragment(_)
                | Self::PrepareCutFragment(_)
                | Self::CommitCutFragment(_)
                | Self::CancelCutFragment(_)
                | Self::PasteFragment(_)
        )
    }
}

/// Schema for a present but nullable value.
fn nullable<T: JsonSchema>(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    generator.subschema_for::<Option<T>>()
}

/// Deserialize a present value; an explicit `null` stays invalid.
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// Bound a point, or each point of a list, to the bed.
fn on_bed(schema: &mut schemars::Schema) {
    bound_point(schema, 0.0);
}
/// Bound a relative point to one bed size either way.
fn bed_offset(schema: &mut schemars::Schema) {
    bound_point(schema, -300.0);
}
fn bound_point(schema: &mut schemars::Schema, min: f64) {
    let schema = schema.as_object_mut().expect("point schema");
    let properties = if schema.contains_key("items") {
        &mut schema["items"]["properties"]
    } else {
        &mut schema["properties"]
    };
    for axis in ["x", "y"] {
        properties[axis]["minimum"] = min.into();
        properties[axis]["maximum"] = 300.0.into();
    }
}

/// Require the manual Distance where the command cannot run without one.
fn require_distance<const REQUIRED: bool>(schema: &mut schemars::Schema) {
    if REQUIRED && let Some(Value::Array(required)) = schema.get_mut("required") {
        required.push("manual_distance_mm".into());
    }
}

const SHA256: &str = "^[0-9a-f]{64}$";
const MAX_TARGETS: usize = MAX_SHAPES + MAX_GROUPS;

commands! {
    /// Validate a local captured snapshot directory, persist it at an explicit cache path, and load
    /// it without editing the document.
    ImportMaterialCatalogue(ImportMaterialCatalogueArgs) = LOCAL,
    /// Load and validate an existing local catalogue cache. Replaces the shared loaded catalogue
    /// without editing the document.
    LoadMaterialCatalogue(CataloguePathArgs) = LOCAL,
    /// Read loaded catalogue snapshot identity, source versions, query coverage and counts.
    MaterialCatalogueStatus(NoArgs) = READ,
    /// Read one bounded material name and thickness by ID from an explicitly matching loaded
    /// snapshot.
    MaterialSummary(MaterialSummaryArgs) = READ,
    /// Search materials with optional exact category, subcategory, device, head, source, power and
    /// processing filters; returns bounded summaries in material-ID order.
    SearchMaterials(MaterialSearchArgs) = READ,
    /// Page every exact recipe variant for a material, including unsupported reasons and complete
    /// recipe identity.
    MaterialRecipes(MaterialRecipesArgs) = READ,
    /// Apply one supported exact catalogue recipe to explicit vector targets as one undoable
    /// document transaction. Requires the loaded snapshot digest.
    ApplyMaterialRecipe(ApplyMaterialRecipeArgs) = NONE.guarded(),
    /// List the owner's saved recipes, favourites first, and the starred catalogue recipes.
    UserRecipes(UserRecipesArgs) = READ,
    /// Save processing settings as a named recipe in the owner's library: the active settings that
    /// the targets share, or explicit settings. The document is unchanged. Saving from targets
    /// checks the document guards, so stale targets are refused.
    SaveUserRecipe(SaveUserRecipeArgs) = LOCAL.guarded().attached(),
    /// Rename a saved recipe or change its material, thickness and notes; settings are replaced
    /// only when given.
    UpdateUserRecipe(UpdateUserRecipeArgs) = SET.attached(),
    /// Copy a saved recipe as "<name> copy".
    DuplicateUserRecipe(RecipeIdArgs) = LOCAL.attached(),
    /// Delete a saved recipe and its favourite star.
    DeleteUserRecipe(RecipeIdArgs) = DELETE.attached(),
    /// Star or unstar a saved recipe or a catalogue recipe variant.
    SetRecipeFavourite(RecipeFavouriteArgs) = SET.attached(),
    /// Apply a saved recipe as one undoable edit: to explicit targets, which take the recipe's
    /// process type, or without targets to every object of the active sheet already using it.
    ApplyUserRecipe(ApplyUserRecipeArgs) = EDIT.guarded(),
    /// Read the canvas Material context, vector operations and Fill settings for one Output scope.
    CanvasMaterialState(ScopeArgs) = READ,
    /// Preview applying a canvas Material choice and explicit recipe variants without editing the
    /// document.
    PreviewCanvasMaterial(ApplyCanvasMaterial) = READ.guarded(),
    /// Apply a canvas Material choice and explicit recipe variants against the previewed context
    /// fingerprint as one undoable edit.
    ApplyCanvasMaterial(ApplyCanvasMaterial) = EDIT.guarded(),
    /// Set one shape's vector operation (Score, Fill, Cut or Foil) with a selection epoch guard.
    SetVectorOperation(SetVectorOperationArgs) = EDIT.guarded(),
    /// Set the vector operation (Score, Fill, Cut or Foil) of explicit targets with a selection epoch
    /// guard.
    SetTargetsVectorOperation(SetTargetsVectorOperationArgs) = EDIT.guarded(),
    /// Replace one shape's retained Fill settings with a selection epoch guard.
    SetFillSettings(SetFillSettingsArgs) = EDIT.guarded(),
    /// Change only the named Fill settings of explicit targets; unnamed fields keep each object's
    /// value.
    PatchTargetsFillSettings(PatchTargetsFillSettingsArgs) = EDIT.guarded(),
    /// Change only the named hot foil pen settings of explicit Foil targets; unnamed fields keep
    /// each object's value.
    PatchTargetsFoilSettings(PatchTargetsFoilSettingsArgs) = EDIT.guarded(),
    /// Hide or show, lock or unlock explicit targets in one undoable edit. Hidden objects are not
    /// drawn or output; locked ones cannot be picked on the canvas or changed until unlocked.
    /// Both stay in the object list and are saved. An omitted state is left unchanged.
    SetObjectState(SetObjectStateArgs) = NONE.guarded(),
    /// Read active-sheet metadata. Multiple sheets and bitmap assets require whole-design
    /// project-file Save/Open; JSON and SVG export only the active sheet.
    Document(NoArgs) = NONE,
    /// Create a new empty document and clear undo history.
    NewDocument(NoArgs) = NONE.guarded().replaces_document(),
    /// Rename the logical project title in one Undo step, preserving its file path and artwork.
    /// Names are trimmed and limited to 128 characters without controls.
    RenameProject(NameArgs) = SET.guarded(),
    /// List ordered sheets, active sheet ID and deleted-sheet recovery availability within the
    /// current design.
    ListSheets(NoArgs) = hints(Some(true), Some(false), Some(false), Some(true)),
    /// Add and activate a blank sheet, copying current material and processing defaults
    /// independently.
    AddSheet(NoArgs) = EDIT.guarded(),
    /// Activate a sheet by stable sheet_id; retain its artwork and history and retire prior
    /// physical preparation.
    SwitchSheet(SheetArgs) = SET.guarded(),
    /// Rename a sheet; trim whitespace and reject blank, control characters or names over 128
    /// characters.
    RenameSheet(RenameSheetArgs) = SET.guarded(),
    /// Copy a sheet's artwork and settings into a new sheet with a fresh identity and history.
    DuplicateSheet(SheetArgs) = EDIT.guarded(),
    /// Move a sheet to a zero-based destination_index within the design.
    MoveSheet(MoveSheetArgs) = SET.guarded(),
    /// Delete a sheet, retaining one recovery slot. Set confirm_populated for artwork; the last
    /// sheet cannot be deleted.
    DeleteSheet(DeleteSheetArgs) = DELETE.guarded(),
    /// Restore and activate the last deleted sheet, including its artwork, settings and history.
    RecoverDeletedSheet(NoArgs) = EDIT.guarded(),
    /// Serialize only the active sheet as formatted JSON. Use save_file to preserve every sheet in
    /// the design.
    Json(NoArgs) = NONE,
    /// Export only the active sheet as SVG markup. Use save_file to preserve every sheet in the
    /// design.
    Svg(NoArgs) = NONE,
    /// Replace from strict asset-free JSON in the current document format; older formats are
    /// refused. Clears undo history. Use open_file for self-contained bitmap projects.
    LoadJson(LoadArgs) = NONE.guarded().replaces_document(),
    /// Open a bounded local JSON document, self-contained bitmap project or xTool Studio `.xs`
    /// project (unsaved, with `warnings`); clears undo history on success.
    OpenFile(FileArgs) = NONE.guarded().replaces_document(),
    /// Save the complete current project, including bitmap assets when present, with atomic
    /// replacement.
    SaveFile(FileArgs) = NONE.guarded(),
    /// Export the current SVG to a local path with atomic replacement.
    ExportSvgFile(ExportSvgArgs) = NONE.guarded(),
    /// Prepare an offline planar job from the current document and explicit fixture context; return
    /// bounded counts, size and SHA-256 only. No file write or device operation; machine
    /// qualification remains false.
    PrepareJob(PrepareJobArgs) = READ.guarded(),
    /// Inspect an offline rectangular frame plan for explicit selected shapes and caller-declared
    /// position metadata. Returns corners, speed, zero commanded power, one cycle and digest;
    /// authenticates no device observation and generates no firmware commands or device traffic.
    PrepareFramePlan(PrepareFramePlanArgs) = READ.guarded(),
    /// Render an immutable offline zero-power, one-cycle frame job from the guarded current
    /// document and explicit frame inputs. Returns UTF-8 G-code and hashes without device traffic
    /// or motion authority.
    PrepareFrameJob(PrepareFramePlanArgs) = READ.guarded(),
    /// Prepare and open the shared offline viewer with explicit manual setup. Replaces its
    /// transient playback state without changing the document or enabling hardware.
    BeginPreparedPreview(PrepareJobArgs<true>) = LOCAL.guarded(),
    /// Read the shared viewer's bounded playback state, or null when closed. Progress follows its
    /// visual clock, not machine execution time.
    GetPreparedPreview(NoArgs) = PEEK,
    /// Control the shared viewer using its latest generation and control revision. Supports
    /// artwork/path, play/pause, distance seek, speed, trajectory visibility and close; no device
    /// actions.
    ControlPreparedPreview(PlaybackControlArgs) = LOCAL.guarded(),
    /// Compile the current document with explicit fixture context and atomically replace the named
    /// local file with G-code or a single-task ZIP. Returns bounded hashes and sizes; never uploads
    /// or starts a device job.
    ExportJobFile(ExportJobArgs) = EXPORT.guarded(),
    /// Import one supported SVG rectangle into the current document as one undoable edit.
    ImportSvg(SvgArgs) = NONE.guarded(),
    /// Import one supported SVG rectangle from a bounded local file into the current document.
    ImportSvgFile(FileArgs) = NONE.guarded(),
    /// Import a PNG, JPEG or WebP image as retained editable artwork with one undo step; returns
    /// bounded asset metadata.
    ImportBitmapFile(BitmapFileArgs) = NONE.guarded(),
    /// Set retained Engrave settings for bitmap targets atomically. This does not generate or run a
    /// job.
    SetEngraveSettings(EngraveTargetsArgs) = NONE.guarded(),
    /// Read common Engrave settings for bitmap targets; mixed values remain explicit.
    CommonEngraveSettings(TargetsQueryArgs) = READ,
    /// Import SVG text as one grouped design, preserving relative geometry and one Undo
    /// transaction; skipped content is listed in `warnings`. Optional unit_profile selects
    /// studio72 (default) or svg96 for pixel roots.
    ImportSvgDesign(SvgDesignArgs) = NONE.guarded(),
    /// Import a local SVG, DXF, PDF or PDF-compatible Illustrator (.ai) file as one grouped design
    /// with one Undo transaction; the format is recognised from the content. Unsupported content
    /// (text, images, clipping, hatches, dimensions) is skipped and listed in `warnings`. DXF uses
    /// $INSUNITS (mm when unset); PDF uses points. Optional unit_profile selects studio72 (default)
    /// or svg96 for SVG pixel roots.
    ImportDesignFile(DesignFileArgs) = NONE.guarded(),
    /// Replace or toggle the shared ordered selection without changing document history.
    SelectTargets(SelectTargetsArgs) = NONE.guarded(),
    /// Read the transient document incarnation, edit generation and selection epoch for guarded
    /// fragment Paste.
    ClipboardGuard(NoArgs) = NONE.guarded(),
    /// Export a bounded portable artwork fragment file without editing the document; no OS
    /// clipboard claim.
    CopyFragment(ClipboardExportArgs) = NONE.guarded(),
    /// Export artwork and prepare a single-use Cut ticket; source remains until explicit
    /// acknowledged commit.
    PrepareCutFragment(ClipboardExportArgs) = NONE.guarded(),
    /// Acknowledge receipt of the exact digest and delete the captured roots if all guards still
    /// match; never OS clipboard authority.
    CommitCutFragment(ClipboardCommitArgs) = NONE.guarded(),
    /// Retire a pending Cut ticket without changing artwork or history.
    CancelCutFragment(ClipboardCancelArgs) = NONE.guarded(),
    /// Import an own-format bounded fragment file atomically with fresh IDs, raster closure and
    /// exact font dependencies.
    PasteFragment(ClipboardPasteArgs) = NONE.guarded(),
    /// Duplicate explicit artwork in place with independent profiles and fresh shape/group IDs.
    DuplicateTargets(TargetsArgs) = NONE.guarded(),
    /// Group explicit targets while preserving inner groups and geometry in one history step.
    GroupTargets(TargetsArgs) = NONE.guarded(),
    /// Remove one wrapper from each explicit group, preserving nested children.
    UngroupTargets(TargetsArgs) = NONE.guarded(),
    /// Delete explicit selected subtrees and clean up their containing groups atomically.
    DeleteTargets(TargetsArgs) = NONE.guarded(),
    /// Select every shown, unlocked shape with the same kind, operation or operation settings as
    /// any explicit target, replacing the selection.
    SelectSame(SelectSameArgs) = NONE.guarded(),
    /// Delete unlocked shapes whose geometry and place equal a shape behind them, in one undoable
    /// edit. Returns the removed shape ids.
    DeleteDuplicates(NoArgs) = NONE.guarded(),
    /// Set a validated persistent name on an existing shape or group in one undoable edit.
    RenameObject(RenameObjectArgs) = NONE.guarded(),
    /// Move selected shape/group roots to a group or document root, optionally before a destination
    /// sibling, preserving leaf settings.
    MoveObjects(MoveObjectsArgs) = NONE.guarded(),
    /// Read aggregate bounds of normalized explicit targets in millimetres.
    TargetsBounds(TargetsQueryArgs) = READ,
    /// Where a box (or a point, with no size) dragged to x, y lands with snapping: the nearest
    /// edge, centre or node of another object or the bed, a guide or the grid within tolerance_mm
    /// (the editor uses 4 screen pixels). The moving targets are ignored. Returns the snapped x
    /// and y, the correction and the smart guide lines. Reads only.
    SnapPosition(SnapPositionArgs) = READ,
    /// Translate normalized target leaves once by the same delta in one history step.
    TranslateTargets(TranslateTargetsArgs) = NONE.guarded(),
    /// Rotate retained targets clockwise by degrees around their union center in one undoable edit.
    RotateTargets(RotateTargetsArgs) = NONE.guarded(),
    /// Reflect retained targets horizontally or vertically around their shared projected local-box
    /// center in one history step, preserving editable data and selection.
    FlipTargets(FlipTargetsArgs) = NONE.guarded(),
    /// Combine closed vector shapes, back-most first, into one compound path in one undoable
    /// edit: union (weld), subtract (back-most minus the rest), intersect, exclude (overlaps
    /// become holes) or remove_overlap (each shape trimmed by those in front of it). The result
    /// keeps the back-most shape's id and settings (remove_overlap keeps each shape's own) and is
    /// selected. Lines, open paths and bitmaps are refused.
    CombineTargets(CombineTargetsArgs) = NONE.guarded(),
    /// Add a new offset path around closed vector shapes or text, keeping them: external,
    /// inner or both (one path each), Miter/Round/Bevel corners, 0-25.4 mm (default 2 mm,
    /// external, round). Overlapping shapes are offset as one; outer_only leaves holes such as
    /// letter counters out. One undoable edit; the new paths are selected.
    OffsetTargets(OffsetTargetsArgs) = NONE.guarded(),
    /// Join two or more closed vector shapes into one compound path that fills even-odd (a
    /// contour inside another is a hole), in the back-most shape's place with its id and
    /// settings; one undoable edit. The compound is selected.
    MakeCompound(TargetsArgs<1>) = NONE.guarded(),
    /// Split compound paths into one path per contour, each keeping the compound's settings; one
    /// undoable edit. The pieces are selected.
    ReleaseCompound(TargetsArgs<1>) = NONE.guarded(),
    /// Studio's Mask: a closed vector shape (`mask`, default the front-most targeted vector)
    /// clips the other targeted images and closed shapes, which then show and burn only inside
    /// it. They keep their own geometry until the mask is released; the mask shape itself is
    /// not processed. One undoable edit; returns the mask's id.
    MakeClippingMask(ClippingMaskArgs) = NONE.guarded(),
    /// Release the clipping masks the targets are in (as mask or clipped object), giving the
    /// objects back whole. One undoable edit; returns the released shapes' ids.
    ReleaseClippingMask(TargetsArgs<1>) = NONE.guarded(),
    /// Trim (LightBurn's Trim, Studio's Scissors): remove the piece of a vector under x, y (mm)
    /// between its nearest crossings with the shown vectors or itself, in one undoable edit.
    /// target is a shape id; omitted, the shown, unlocked vector nearest the point within
    /// tolerance_mm (default 0.5) is trimmed. The shape keeps its id and settings and becomes an
    /// open path; a contour that nothing crosses goes whole, and a shape with nothing left is
    /// deleted. Returns the shape's id, or null when it was deleted.
    TrimAt(TrimAtArgs) = NONE.guarded(),
    /// Set the aggregate X or Y of explicit targets in one history step.
    SetTargetsPosition(PositionTargetsArgs) = NONE.guarded(),
    /// Arrange selected shapes/groups within each parent, preserving existing sibling order;
    /// flatten the first-descendant group tree, including interleaved groups. One undoable edit;
    /// preserves geometry and settings. Step moves may change again on repetition.
    ReorderTargets(ReorderTargetsArgs) = EDIT.guarded(),
    /// Align shapes of any kind and groups (each group moves whole) by edge or centre to their
    /// combined bounds, the bed (one target is enough) or a key target, in one undoable edit.
    AlignTargets(AlignTargetsArgs) = SET.guarded(),
    /// Scale shapes and groups as one block to the largest size that fits the bed (work area),
    /// keeping the aspect ratio, and centre them on it. One undoable edit. To centre without
    /// scaling, use align_targets with mode "center" and relative_to "bed_as_one".
    FitTargetsToBed(FitTargetsToBedArgs) = SET.guarded(),
    /// Space at least three shapes or groups evenly along an axis, by equal gaps between edges or
    /// equal distances between centres; the outermost stay put. One undoable edit.
    DistributeTargets(DistributeTargetsArgs) = EDIT.guarded(),
    /// Smart nesting: pack shapes and groups (each moved whole) into an area (default the bed),
    /// with spacing_mm (default 1) between parts and half of it as a margin. mode "standard"
    /// packs bounding boxes, largest first, filling rows (direction horizontal) or columns
    /// (vertical) from the top left; "compact" packs true outlines so parts sit in each other's
    /// hollows; "matrix" lines parts up in equal cells in selection order. rotate (Auto-Rotate)
    /// lets a part turn (90°, its tightest angle, and 180° in compact) when that places it
    /// better. Parts that do not fit stay where they are and are listed in unplaced. One
    /// undoable edit.
    NestTargets(NestTargetsArgs) = EDIT.guarded(),
    /// Array shapes or groups, as one block: a grid (columns right, rows down, spacing between
    /// edges or centres) or copies round a circle (optionally turned with their angle). Adds
    /// independent copies, keeps the source and selects all of them, in one undoable edit.
    ArrayTargets(ArrayTargetsArgs) = EDIT.guarded(),
    /// Resize the aggregate box of explicit targets to a width and/or height in one undo step,
    /// keeping its anchor (a corner, side middle or center; default top_left) in place, as the
    /// canvas handles do (center for Alt). Optional aspect lock.
    ResizeTargets(ResizeTargetsArgs) = NONE.guarded(),
    /// Set the aggregate bounds of explicit targets in one undo step.
    SetTargetsBounds(BoundsTargetsArgs) = NONE.guarded(),
    /// Read shared processing profiles, or null when explicit targets differ.
    TargetsProcessingSettings(TargetsQueryArgs) = READ,
    /// Read aggregate Output eligibility in the explicit project processing scope.
    TargetsOutputState(OutputQueryArgs) = READ,
    /// Set selected leaves Output eligibility atomically with one history entry.
    SetTargetsOutput(OutputSetArgs) = NONE.guarded(),
    /// Set active processing mode on each explicit target leaf once.
    SetTargetsProcessingMode(ModeTargetsArgs) = NONE.guarded(),
    /// Set one processing profile on explicit targets, retaining other profiles.
    SetTargetsProcessSettings(SettingsTargetsArgs) = NONE.guarded(),
    /// Patch supplied power, speed or passes on matching active Score/Cut leaves in one undoable
    /// edit; omitted fields retain each leaf's value. Rejects Fill and mixed active modes. Cut
    /// also takes kerf offset (mm, positive moves outer outlines outward and holes inward),
    /// overcut and tabs (by count or spacing, size, power); they apply to closed outlines.
    PatchTargetsProcessSettings(PatchSettingsTargetsArgs) = NONE.guarded(),
    /// Copy identical full active Score/Cut profiles and Output from explicit targets to the
    /// application buffer. Conservative full-profile equality; no document edit. Retained across
    /// project switches in this process.
    CopyProcessingSettings(TargetsArgs<1>) = NONE.guarded(),
    /// Paste copied Score/Cut profile, active operation and Output with clipboard generation guard.
    /// Preserves destination inactive profiles; reports eligible/skipped leaves and one history
    /// entry even for same values.
    PasteProcessingSettings(PasteProcessingSettingsArgs) = NONE.guarded(),
    /// Read this application's processing clipboard availability, operation and generation; no raw
    /// payload.
    ProcessingClipboardStatus(NoArgs) = NONE,
    /// The cut list: the layers (colours 1-16) in use, in the order the job runs them, each with
    /// its colour, Output switch, settings, object count and how many objects have their own
    /// settings (per-object overrides).
    ListLayers(NoArgs) = READ,
    /// Put the targets' vector objects on a layer (colour 1-16) so they take its settings; objects
    /// that had their own settings follow the layer again. A colour not in use yet becomes a layer
    /// at the end of the cut list with the first object's settings. One undoable edit.
    SetTargetsLayer(TargetsLayerArgs) = EDIT.guarded(),
    /// Change one layer: output (whether its objects go out with the job), operation, and score,
    /// cut or fill settings patches. Objects following the layer take the new settings; objects
    /// with their own settings keep them. One undoable edit.
    SetLayer(crate::layers::LayerEdit) = SET.guarded(),
    /// Move a layer to a position in the cut list (0 runs first). One undoable edit.
    MoveLayer(MoveLayerArgs) = SET.guarded(),
    /// Put a photo of the machine bed (PNG, JPEG or WebP, up to 32 MB) under the artwork to place
    /// designs on scrap; replaces an earlier one. Large photos are scaled to 1600 px on the long
    /// side. A photo showing all four corner markers (add_bed_markers) places itself and replies
    /// found_markers: true; otherwise mark its corners with set_bed_photo. A picture only: jobs
    /// never include it. One undoable edit.
    ImportBedPhoto(FileArgs) = EDIT.guarded(),
    /// Add four corner markers as artwork at the bed's corners: engrave them on scrap, or export
    /// and print them at 100 %. A bed photo showing all four places itself on import. One undoable
    /// edit.
    AddBedMarkers(NoArgs) = EDIT.guarded(),
    /// Mark the bed photo: the stored photo's pixels of the area's four corners (top-left,
    /// top-right, bottom-right, bottom-left), the bed area they mark (mm; whole bed by default),
    /// opacity and whether it shows. The photo is straightened onto the bed. One undoable edit.
    SetBedPhoto(crate::bed_photo::BedPhotoEdit) = SET.guarded(),
    /// Remove the bed photo. One undoable edit.
    ClearBedPhoto(NoArgs) = EDIT.guarded(),
    /// Set explicit signed32 layer/priority keys atomically for selected leaves or groups; one
    /// shared Undo.
    SetPlanningKeys(PlanningKeysArgs) = SET.guarded(),
    /// Choose document_order, stable_layer_priority manual override (explicit keys required), or
    /// opt-in auto_contained_nearby. Auto requires an explicit offline routing start in the
    /// ordinary Process context and qualifies only unchanged renderer-grid closed Rectangle/Path
    /// contours; unsupported geometry refuses without fallback. Does not prepare, upload or start a
    /// device.
    SetProcessingOrdering(ProcessingOrderingArgs) = SET.guarded(),
    /// Find artwork intersecting a document-space marquee; returns logical targets without changing
    /// selection.
    MarqueeTargets(MarqueeArgs) = READ,
    /// Select a shape or group in the shared editor, or clear selection with null.
    SelectTarget(SelectionArgs) = NONE.guarded(),
    /// Read geometric bounds of one shape or group in millimetres.
    TargetBounds(TargetArgs) = READ,
    /// Measure from one point to another, or between the bounds centres of two shapes (then also
    /// the clear gap between their bounds per axis), in millimetres. The angle is in degrees
    /// counter-clockwise from +X as seen on screen. Never changes the document.
    Measure(MeasureArgs) = READ,
    /// Set one shape or group's left or top position in millimetres as one undoable edit.
    SetTargetPosition(PositionArgs) = NONE.guarded(),
    /// Set one shape or group's width or height in millimetres, optionally preserving aspect ratio,
    /// as one undoable edit.
    ResizeTarget(ResizeTargetArgs) = NONE.guarded(),
    /// Move one shape or group by signed millimetre deltas as one undoable edit. Optionally guard
    /// against selection changes with expected_selection_epoch.
    TranslateTarget(TranslateTargetArgs) = NONE.guarded(),
    /// Read the combined geometric bounds of a group.
    GroupBounds(GroupArgs) = READ,
    /// Read common retained group settings; null means members have mixed values.
    GroupProcessingSettings(GroupArgs) = READ,
    /// Set active processing mode for every group member in one Undo transaction.
    SetGroupProcessingMode(GroupModeArgs) = NONE.guarded(),
    /// Update a retained processing profile for every group member in one Undo transaction.
    SetGroupProcessSettings(GroupSettingsArgs) = NONE.guarded(),
    /// Remove a group while preserving its shapes and settings; one Undo transaction.
    Ungroup(GroupArgs) = NONE.guarded(),
    /// Clear the document and undo history.
    Clear(NoArgs) = NONE.guarded().replaces_document(),
    /// Add a rectangle in millimetres within the active document canvas, at most 300 by 300 mm.
    AddRectangle(RectangleArgs) = NONE.guarded(),
    /// Create and select one rectangle from positive millimetre bounds in one Undo step, with
    /// optional corners (radius and style). A required selection epoch refuses changed selection;
    /// attached use also requires current document identity and revision.
    CreateRectangle(CreateRectangleArgs) = EDIT.guarded(),
    /// Set the corner radius (mm, clamped to half the shorter side; 0 is sharp) and optional
    /// style (round, inverted_round, chamfer; omitted keeps each rectangle's) of the rectangles
    /// among explicit targets, in one undoable edit.
    SetCornerRadius(SetCornerRadiusArgs) = EDIT.guarded(),
    /// Add a material test grid as one Undo step and select it: one cell per column and row, each
    /// with its own Score, Engrave (fill), Cut or Bitmap settings (Bitmap cells are black images
    /// engraved as bitmaps; column and row parameters among power,
    /// speed, passes and focus, spaced linearly and rounded to whole numbers, or tenths of a mm for
    /// focus), plus text labels scored at 50 % and 150 mm/s. A focus test steps the focus offset:
    /// each cell's Z is the Distance plus its offset, and Process refuses a Z outside 0–33 mm. Without a position the grid is centred on the canvas; without a grid it
    /// is a Score test of power 10–100 % in 5 columns by speed 10–300 mm/s in 5 rows.
    CreateMaterialTestGrid(CreateMaterialTestGridArgs) = EDIT.guarded(),
    /// Generate a finger-joint box (panels laid out flat; lid closed, open, sliding or hinged), a
    /// hexagon box, a joint fit test (finger-joint pairs at several kerfs, labels set to Score), a
    /// jigsaw puzzle (border and cut lines) or a tag (rounded rectangle with a hole) as compound
    /// paths, centred on `center` or the canvas, grouped and selected. One undoable edit; returns
    /// the new ids. Omitted parameters take their defaults; unusable ones are refused with what to
    /// change.
    Generate(GenerateArgs) = EDIT.guarded(),
    /// Create and select one directed open Line from a start point and signed endpoint delta in one
    /// Undo step. A required selection epoch refuses changed selection; attached use also requires
    /// current document identity and revision.
    CreateLine(CreateLineArgs) = EDIT.guarded(),
    /// Create and select one retained regular Polygon from positive nominal millimetre bounds in
    /// one Undo step, initially with three corners. The projected contour may have a smaller true
    /// bounding box.
    CreatePolygon(CreatePrimitiveArgs) = EDIT.guarded(),
    /// Create and select one retained Star from positive nominal millimetre bounds in one Undo
    /// step, initially with five outer corners and 0.382 inner scale.
    CreateStar(CreatePrimitiveArgs) = EDIT.guarded(),
    /// Set the selected Polygon corner count (3–60) as one guarded Undo edit; a no-op adds no
    /// history.
    SetPolygonCount(SetPrimitiveCountArgs<3>) = EDIT.guarded(),
    /// Set the selected Star outer corner count (5–60) as one guarded Undo edit; a no-op adds no
    /// history.
    SetStarCount(SetPrimitiveCountArgs<5>) = EDIT.guarded(),
    /// Set the selected Star inner scale (0.001–1) as one guarded Undo edit; a no-op adds no
    /// history.
    SetStarInnerScale(SetStarInnerScaleArgs) = EDIT.guarded(),
    /// Create and select one retained ellipse from positive millimetre bounds as one guarded Undo
    /// step. The optional selection epoch rejects a changed selection.
    AddEllipse(EllipseArgs) = EDIT.guarded(),
    /// Add a polyline from two or more millimetre points within the active document canvas.
    AddPath(PathArgs) = NONE.guarded(),
    /// List available exact font identities and readable family/style names without returning font
    /// bytes, and under `missing` the fonts the open project names that aren't installed (that
    /// text keeps its saved outline until another font is picked).
    ListFonts(NoArgs) = NONE,
    /// Create editable text, placed in millimetres either by the middle of its first baseline
    /// (center_x_mm, baseline_y_mm) or by the top-left of its box (left_x_mm, top_y_mm), as a
    /// click with the text tool does. One atomic undoable edit.
    AddText(AddTextArgs) = NONE.guarded(),
    /// Atomically edit text, font or size. The text keeps its baseline and grows from its
    /// alignment edge (start, middle or end). Exact no-ops do not change history; missing fonts
    /// or invalid geometry reject wholly.
    SetText(SetTextArgs) = NONE.guarded(),
    /// Replace a text with its drawn outline: one compound path under the same id, keeping its
    /// place, settings and group. One undoable edit; the path is no longer editable as text.
    ConvertTextToPath(TextIdArgs) = NONE.guarded(),
    /// Replace a text with one editable text per visible letter (spaces dropped), each where it
    /// was drawn, with the text's settings and group. One undoable edit; returns the new ids.
    SplitText(TextIdArgs) = NONE.guarded(),
    /// Give a text CSV data from a file (header row first, RFC 4180 quoting) for its
    /// `{csv:Column}` fields, starting at the first row. One undoable edit. Serial and date
    /// settings live in the text spec's `variables` (set with set_text).
    ImportTextCsv(TextCsvArgs) = NONE.guarded(),
    /// Move every variable text to its next copy (`by`, default 1; -1 goes back) or to copy `to`
    /// (0 is the first CSV row) to preview it: serial numbers count on, CSV fields read that row
    /// and date fields take the current local time. One undoable edit; returns the changed ids.
    AdvanceTextVariables(AdvanceTextVariablesArgs) = NONE.guarded(),
    /// Lay a text along a path or shape (any but text and bitmaps): the shape leaves the document
    /// and the text keeps it, its middle at half the path's length. One undoable edit.
    AttachTextToPath(AttachTextArgs) = NONE.guarded(),
    /// Give a text on a path back its path as its own shape (its old id unless reused) and lay
    /// the text straight again. One undoable edit; returns the path's id.
    DetachTextFromPath(TextIdArgs) = NONE.guarded(),
    /// Trace an image into one new compound path laid exactly over it and select the path; the
    /// image stays. Outline mode traces the edges of the dark areas (a filled path), centreline
    /// mode the middle of dark strokes (open lines). One undoable edit; returns the path's id.
    TraceBitmap(TraceBitmapArgs) = NONE.guarded(),
    /// Studio's Crop: cut an image to `rect` (its own pixels from the top left; omitted, the
    /// whole image), narrowed around its centre to `ratio` (free, 1:1, 4:3, 3:2 or 16:9; a tall
    /// rectangle takes it upright). The kept pixels stay where they were. One undoable edit;
    /// `changed` is false, with no history, when nothing would be cut.
    CropBitmap(CropBitmapArgs) = NONE.guarded(),
    /// Add a QR code or barcode `width_mm` wide, centred on `center`, and select it. One undoable
    /// edit; data the symbology can't encode is refused with what it takes.
    AddCode(AddCodeArgs) = NONE.guarded(),
    /// Change a QR code or barcode's kind, data, error correction or inversion; it keeps its width,
    /// direction and centre. One undoable edit; an exact no-op adds no history.
    SetCode(SetCodeArgs) = NONE.guarded(),
    /// Studio's node editor: one edit of a vector shape's nodes, addressed by contour and node
    /// index in world millimetres (read them with `path_nodes`). A shape that is not yet a path
    /// (rectangle, ellipse, polygon, line…) becomes one on its first node edit. One undoable edit.
    EditPath(EditPathArgs) = NONE.guarded(),
    /// The nodes of a vector shape as `edit_path` addresses them: contours of nodes with their
    /// handles, in world millimetres.
    PathNodes(IdArgs) = NONE,
    /// Read the current shared Vector editor state and lifecycle selection without contacting a
    /// device.
    VectorState(NoArgs) = NONE,
    /// Studio's pen (Vector, P): enter an empty pen path; one active editor is allowed.
    VectorBegin(NoArgs) = NONE.guarded(),
    /// Add one pen node as one undoable transition: a click gives a sharp node, a click-drag
    /// (`handle`) a symmetric curve node; the first node's point closes and finishes the path.
    VectorAddPoint(VectorPointArgs) = NONE.guarded(),
    /// Complete an active pen path with at least two nodes as one selected open path and a
    /// separate undo step.
    VectorFinish(NoArgs) = NONE.guarded(),
    /// Clear the active node indication first; a second Escape completes a valid Vector.
    VectorEscape(NoArgs) = NONE.guarded(),
    /// Explicitly abandon the current unfinished Vector and its transient history.
    VectorDiscard(NoArgs) = NONE.guarded(),
    /// Move or resize a shape by ID within the active document canvas, in millimetres.
    SetBounds(BoundsArgs) = NONE.guarded(),
    /// Resize one rectangle from its top-left corner in millimetres; lock_aspect explicitly
    /// controls proportional height. One undoable edit.
    ResizeRectangleWidth(RectangleWidthArgs) = NONE.guarded(),
    /// Resize a rectangle outward from its bottom-right corner using millimetre deltas; preserve
    /// top-left, optionally preserve aspect ratio, and create one undo step.
    ResizeRectangleCorner(RectangleCornerArgs) = NONE.guarded(),
    /// Delete a shape by ID.
    Delete(IdArgs) = NONE.guarded(),
    /// Undo the most recent document or Vector editor transition.
    Undo(NoArgs) = NONE.guarded(),
    /// Redo the most recently undone document or Vector editor transition.
    Redo(NoArgs) = NONE.guarded(),
    /// List the undo history oldest first: each step's name (such as "Move" or "Combine: Union")
    /// and whether it is applied, plus `position`, the number of applied steps.
    UndoHistory(NoArgs) = READ,
    /// Undo or redo until `position` steps of `undo_history` are applied, as one guarded request.
    SetHistoryPosition(crate::controller::HistoryPositionArgs) = NONE.guarded(),
    /// Read the static document shape summary: each shape's id, kind, bounds in millimetres and
    /// vector operation. This does not report execution progress.
    Preview(NoArgs) = NONE,
    /// Draw the active sheet as a PNG picture to check a design by eye: the bed white with a light
    /// 10 mm grid and grey outside it; Cut red, Score blue, Fill filled black, images as grey
    /// frames. Shows the whole bed, only `targets` framed to their bounds, or an `area` in
    /// millimetres; the longer side is `max_px` pixels (64–2048, default 1024). Never changes the
    /// document.
    RenderCanvas(RenderCanvasArgs) = READ,
    /// Compile one rectangle into an offline one-pass Score motion preview. Omitted settings use
    /// retained Score power/speed, independent of active mode and pass count; explicit settings are
    /// a read-only diagnostic override. Explicit offsets and provenance are required. Does not
    /// alter the document or contact hardware; not a complete machine job.
    PreviewScoreRectangle(ScoreArgs) = READ.guarded(),
    /// Compile one-pass Score documents only; rejects active Cut or multiple passes. Uses
    /// rectangles and supported open straight Vectors with retained Score settings into independent
    /// offline outlines in local document order. Fails wholly on unsupported contents; no verified
    /// machine sequence, travel, job or hardware activity.
    PreviewScoreDocument(ScoreDocumentArgs) = READ.guarded(),
    /// Persist rectangle or completed Vector Score power and speed as one undoable edit; preserves
    /// passes, Cut settings and active mode. No hardware effect.
    SetScoreSettings(SetScoreArgs) = NONE.guarded(),
    /// Read an object's active processing mode and retained Score/Cut profiles.
    ProcessingSettings(IdArgs) = READ,
    /// Select Score or Cut without replacing either retained profile; one undoable edit.
    SetProcessingMode(SetProcessingModeArgs) = NONE.guarded(),
    /// Edit the named Score/Cut profile without activating it; power, speed and 1–10 passes, one
    /// undoable edit.
    SetProcessSettings(SetProcessSettingsArgs) = NONE.guarded(),
    /// Compile active Score/Cut profiles for rectangles, paths and retained curves into an offline
    /// preview with per-object passes, polyline lengths and explicit curve approximation bounds.
    /// Local document order; no full machine job or hardware operation.
    PreviewProcessingDocument(ScoreDocumentArgs) = READ.guarded(),
    /// Read the attached GUI session identity, document identity, revision, dirty state, history
    /// availability, units, and path.
    Session(NoArgs) = NONE.attached(),
    /// List open project tabs with their active state, path and unsaved changes.
    ListProjects(NoArgs) = NONE.attached(),
    /// Create and activate a new project tab, preserving the prior project and its history.
    NewProject(NoArgs) = NONE.guarded().attached(),
    /// Open a saved project in a new tab, preserving all existing projects. An xTool Studio `.xs`
    /// project opens unsaved, with `warnings` naming what was skipped.
    OpenProject(FileArgs) = NONE.guarded().attached(),
    /// Activate an open project by document_id; retains independent history and rejects stale work.
    SwitchProject(SwitchProjectArgs) = NONE.guarded().attached(),
    /// Close the active project. Save first or supply its exact discard_document_id to discard
    /// unsaved changes.
    CloseProject(NoArgs) = NONE.guarded().replaces_document().attached(),
    /// List the recovery copies of unsaved projects left by an earlier run, newest first, with
    /// whether that run ended without closing cleanly. Copies of projects open now are not listed.
    ListRecoverySnapshots(NoArgs) = READ.attached(),
    /// Open a recovery copy by id in a new tab as an unsaved project. It keeps its original file
    /// path, but nothing is written to that file until the project is saved.
    RecoverSnapshot(RecoverSnapshotArgs) = NONE.guarded().attached(),
    /// Delete recovery copies left by an earlier run: the listed ids, or all of them when `ids` is
    /// omitted.
    DiscardRecoverySnapshots(DiscardRecoverySnapshotsArgs) = DELETE.attached(),
    /// Read the owner's effective retained SVG import profile, canvas display units and persistence
    /// diagnostic. Does not alter any document.
    ApplicationPreferences(NoArgs) = READ.attached(),
    /// Atomically persist the owner's profile for future ordinary SVG imports. Existing objects,
    /// history, revision and prepared candidates are unchanged. No document guards or path
    /// argument.
    SetSvgImportProfile(SvgImportProfileArgs) = SET.attached(),
    /// Atomically persist canvas mm/in display units. Existing geometry, view, editable mm fields,
    /// history, revision, SVG import profile and prepared candidates are unchanged. No document
    /// guards or path argument.
    SetDisplayUnits(DisplayUnitsArgs) = SET.attached(),
    /// Star or unstar a font family in the font drawer; the list is an application preference,
    /// kept in starring order, at most 64 families. No document guards.
    SetFontFavorite(FontFavoriteArgs) = SET.attached(),
    /// Put a template first among the recently used in the template browser (an application
    /// preference, newest first, at most 6). No document guards.
    UseTemplate(UseTemplateArgs) = SET.attached(),
    /// List every keyboard shortcut action with its label, current keys and default keys.
    ListShortcuts(NoArgs) = READ.attached(),
    /// Bind a keyboard shortcut action to key chords such as "ctrl-shift-g" ([] unbinds it), or
    /// back to its defaults with null. Refuses a chord another action already uses. No document
    /// guards.
    SetShortcut(ShortcutArgs) = SET.attached(),
    /// Put every keyboard shortcut back to its default. No document guards.
    ResetShortcuts(NoArgs) = SET.attached(),
    /// Apply the keymap file (keymap.json in the config folder, named by application_preferences'
    /// keymap_file) again after editing it by hand: action ids such as "edit.duplicate" to key
    /// chords. A file with clashing or unknown entries is refused and the current shortcuts stay.
    /// The editor window does this by itself when the file changes. No document guards.
    ReloadKeymap(NoArgs) = SET.attached(),
    /// Arrange the editor's panels ("objects", "history", "properties"): `left`, `right` and
    /// `bottom` docks each hold `groups` of tabbed panels split along the dock plus a `size` in
    /// pixels, `floating` panels sit over the canvas and `hidden` lists closed panels. Replaces the
    /// whole layout; parts left out take their defaults ({} is the default layout). Saved as an
    /// application preference; read it back as application_preferences' panel_layout. No
    /// document guards.
    SetPanelLayout(PanelLayoutArgs) = SET.attached(),
    /// Show an editor panel ("objects", "history" or "properties") where it last sat, in front
    /// of its tab group, expanding its dock. Saved like set_panel_layout. No document guards.
    OpenPanel(PanelArgs) = SET.attached(),
    /// Close an editor panel; it keeps its place for when it opens again. No document guards.
    ClosePanel(PanelArgs) = SET.attached(),
    /// Move an editor panel: `target` {"kind":"tab","dock":"left|right|bottom","group":N} adds it as
    /// a tab of group N (a new group when there are fewer), {"kind":"split","dock":..,"index":N}
    /// puts it in a new group before group N, {"kind":"float","x":..,"y":..} floats it over the
    /// canvas at that many pixels from the canvas area's top left (optional width, height), and
    /// {"kind":"window"} opens it in a window of its own (optional width, height); closing that
    /// window docks it again. Properties docks only left or right. No document guards.
    MovePanel(MovePanelArgs) = SET.attached(),
    /// Put a toolbar ("tools" or "selection") in the top strip, down the left or right edge, or
    /// floating over the canvas ("top", "left", "right", "float"). No document guards.
    MoveToolbar(MoveToolbarArgs) = SET.attached(),
    /// List every editor action of the attached window (the menus, shortcuts and command palette
    /// share them): id such as "edit.undo", label, category, whether it can run now and why not,
    /// on/off state for toggles, and current keys. Refused when no editor window is open.
    ListActions(NoArgs) = READ.attached(),
    /// Run one editor action in the attached window, as if chosen from its menu. Queued for the
    /// window; read ui_state's last_action for the outcome. device.framing and device.mark_area
    /// are refused: a person starts those; use send_to_laser instead of device.process. No
    /// document guards; the action uses the window's own guards.
    RunAction(RunActionArgs) = SET.attached(),
    /// Send the open design to the laser through the attached window, as if the person pressed
    /// Process and then Start: the window prepares the job with its current material, Distance and
    /// settings, runs every check it runs for a person (interlocks, Distance, bed bounds), shows
    /// the job on its Process page and uploads it. The laser then waits for its own Start button:
    /// nothing is cut until a person presses it. Queued for the window; read ui_state's
    /// send_to_laser for the stage (preparing, sending, uploading, waiting_for_button, working,
    /// finished, refused with a reason, or outcome_unknown), and job_progress while it runs. A
    /// send refused because another job is still under way is reported in last_action instead.
    SendToLaser(NoArgs) = DEVICE_DESTRUCTIVE.attached(),
    /// What the attached editor window shows: scene, current tool, zoom and pan, the panels in
    /// view (`panels`) and the whole `panel_layout` with its docks and toolbars, open menus and
    /// dialogs, which part has keyboard focus, and the last action run through run_action.
    /// Refused when no editor window is open.
    UiState(NoArgs) = READ.attached(),
    /// Turn snapping on or off for drags, handle resizes and drawing: `objects` snaps to other
    /// objects' edges, centres and nodes, the bed and ruler guides (Studio's Auto-snapping, on by
    /// default, Ctrl+R in the editor); `grid` adds the 5 mm canvas grid while it is on. Omitted fields keep
    /// their value. An application preference; no document guards.
    SetSnapping(SnappingArgs) = SET.attached(),
    /// Replace the ruler guides; an empty list deletes them all. Guides are editor aids for this
    /// session, never objects and never saved. application_preferences lists them.
    SetGuides(GuidesArgs) = SET.attached(),
    /// Turn autosave of recovery copies on or off (on by default) or set how often a project that
    /// keeps changing is copied, 5–600 seconds (default 30). Omitted fields keep their value. An
    /// application preference; no document guards.
    SetAutosave(AutosaveArgs) = SET.attached(),
    /// Draw the app light, dark or following the desktop (`system`, the default). An application
    /// preference; no document guards.
    SetAppearance(AppearanceArgs) = SET.attached(),
    /// Remember where the bed's corners were marked on a bed photo, so the next photo of the
    /// same size on the same bed is placed without marking; null forgets them. An application
    /// preference; no document guards.
    SetBedPhotoCorners(BedPhotoCornersArgs) = SET.attached(),
    /// Read the shared bounded network search results; UDP identities are unauthenticated.
    DeviceDiscovery(NoArgs) = PEEK.attached(),
    /// Start a bounded source-derived network search, optionally by IPv4. Requires current
    /// connection epoch. Poll device_discovery; new physical devices require explicit first-use
    /// certificate review.
    DiscoverDevices(DiscoverDevicesArgs) = DEVICE.attached(),
    /// Select a discovered device with search and connection guards. Reconnect a configured pinned
    /// endpoint or a known simulator; a new physical device returns a certificate review for
    /// explicit trust. No motion or laser operation.
    SelectDiscoveredDevice(SelectDiscoveredDeviceArgs) = DEVICE.attached(),
    /// Accept an explicitly reviewed first-use device certificate and initiate pinned guest
    /// connection. Pass only the live review ID and guards; no substituted endpoint or pin.
    /// Session-only trust; no processing authority.
    TrustDiscoveredDevice(TrustDiscoveredDeviceArgs) = DEVICE.attached(),
    /// Read the attached owner's cached connection state without contacting the device. Connected
    /// does not mean ready for processing.
    DeviceConnection(NoArgs) = PEEK.attached(),
    /// Configure an explicit guest profile locally while disconnected. Clears prior device
    /// observations; does not connect or change the document. Read device_connection first for the
    /// required epoch. Endpoint and certificate pin must be supplied explicitly.
    ConfigureGuestDevice(ConfigureGuestDeviceArgs) = EDIT.attached(),
    /// Explicitly open one pinned read-only device connection and read identity. Optional
    /// expected_connection_epoch prevents connecting a changed configuration. Returns pending. No
    /// automatic retry or physical processing.
    ConnectDevice(ConnectDeviceArgs) = REFRESH.attached(),
    /// Explicitly cancel pending connected reads and close the attached owner's device connection.
    /// Returns pending until the socket owner stops.
    DisconnectDevice(NoArgs) = REFRESH.attached(),
    /// Read the attached owner's cached public device identity snapshot locally. This does not
    /// contact a device or report connection readiness.
    DeviceIdentity(NoArgs) = PEEK.attached(),
    /// Explicitly start one bounded device network identity read in the attached owner. Returns
    /// pending; read the local cached device_identity snapshot later to observe completion. Never
    /// automatically retry refresh. No physical processing action is enabled.
    RefreshDeviceIdentity(NoArgs) = REFRESH.attached(),
    /// Read the attached owner's cached public runtime snapshot locally. This does not contact a
    /// device or imply processing readiness.
    DeviceRuntime(NoArgs) = PEEK.attached(),
    /// Explicitly start one bounded identity and runtime read in the attached owner, reusing its
    /// connection when connected or performing parity on a new one-shot connection when
    /// disconnected. Returns pending; read the cached device_runtime snapshot later. Never
    /// automatically retry refresh. No physical processing action is enabled.
    RefreshDeviceRuntime(NoArgs) = REFRESH.attached(),
    /// Read cached firmware catalogue, download and update state without network I/O.
    FirmwareStatus(NoArgs) = READ.attached(),
    /// Check the fixed official M1 Ultra firmware catalogue using the observed installed version.
    /// Returns pending.
    FirmwareCheck(NoArgs) = DEVICE.attached(),
    /// Download the checked official package and verify its exact length and published digest.
    /// Returns pending; no device write.
    FirmwareDownload(NoArgs) = DEVICE.attached(),
    /// Download and verify the checked official firmware, then begin the update on the exact
    /// simulator epoch. Physical devices are refused; cancellation before verification prevents
    /// initiation.
    FirmwareDownloadAndUpdate(ConnectionEpochArgs<1>) = DEVICE_DESTRUCTIVE.attached(),
    /// Start one verified firmware transfer and commit on the exact connected simulator epoch. Uses
    /// the verified current download, or previously downloaded firmware only when no current
    /// catalogue offer is selected. Physical devices are refused. Inspect firmware_status;
    /// acknowledgement is not installation success.
    FirmwareUpdate(ConnectionEpochArgs<1>) = DEVICE_DESTRUCTIVE.attached(),
    /// Cancel firmware work. A committed or uncertain installation remains unresolved; cancellation
    /// never proves rollback.
    FirmwareCancel(NoArgs) = DEVICE.attached(),
    /// Read the exact firmware attempt outcome using its binding. Target identity requires explicit
    /// acceptance; no retry or update write.
    FirmwareProbe(FirmwareBindingArgs) = DEVICE.attached(),
    /// Accept the exact attempt's observed target identity. Retires prior connection authority;
    /// reconnect is required.
    FirmwareAcceptIdentity(FirmwareBindingArgs) = EDIT.attached(),
    /// Read cached device settings locally. No network request or settings change. Observations
    /// belong only to their recorded connection epoch.
    DeviceSettings(NoArgs) = PEEK.attached(),
    /// Start one bounded read-only settings observation on the expected connected owner. Requires
    /// expected_connection_epoch; never opens a fallback connection or writes settings. Returns
    /// pending; inspect device_settings for completion.
    RefreshDeviceSettings(ConnectionEpochArgs) = REFRESH.attached(),
    /// Write one typed Cut or Engrave level (0..4), or paired purifier timeout (1..600 seconds), on
    /// the exact expected connected owner. Returns pending; inspect device_settings for confirmed
    /// readback or uncertainty. No document edit, disconnected fallback or automatic retry.
    SetDeviceSetting(SetDeviceSettingArgs) = DEVICE.attached(),
    /// Prepare one server-owned immutable candidate from the guarded document with explicit manual
    /// distance and setup. Returns hashes and identity for review; sends no device traffic and does
    /// not qualify physical placement.
    PrepareUpload(PrepareJobArgs<true>) = EDIT.guarded().attached(),
    /// Read a guarded immutable page of saved active vector recipe attribution from the exact
    /// prepared upload candidate. Twenty entries per page, no catalogue/device I/O, no
    /// default/raster settings or physical verification.
    GetUploadCandidateProvenance(UploadCandidateProvenanceArgs) = PEEK.guarded().attached(),
    /// Begin one guarded upload attempt for a previously reviewed candidate and connection epoch.
    /// Uses the existing owner; no arbitrary bytes or automatic retries. Real-device submission
    /// remains unqualified. Configuration acknowledgement never means cutting started.
    BeginUpload(BeginUploadArgs) = DEVICE_DESTRUCTIVE.guarded().attached(),
    /// Read the attached owner's cached upload-attempt status, hashes and progress. No device
    /// polling; distinguish unknown outcome from completion.
    UploadStatus(NoArgs) = PEEK.attached(),
    /// Read the latest cached attempt and nullable local operator report. Operator reported
    /// observations never verify execution or qualify hardware; no device polling or remote
    /// recording.
    UploadOperatorObservation(NoArgs) = PEEK.attached(),
    /// Read the shared simulator-only processing observation for its bound attempt and connection
    /// epoch. Configuration, command acknowledgement and observed execution remain distinct;
    /// unknown never means complete.
    ProcessingStatus(NoArgs) = PEEK.attached(),
    /// Read where the current processing attempt is on its toolpath: share done, elapsed and
    /// approximate remaining time, toolpath vertex index, length done and head position. The
    /// device reports only its state, so the position is modelled from working time with the
    /// calibrated motion model; only the device's finished state reports 1. Null without an
    /// attempt or a model.
    JobProgress(NoArgs) = PEEK.attached(),
    /// List recent completed jobs with their estimated and actual processing times (oldest first,
    /// at most 100), recorded from the device's working and finished status, to recalibrate the
    /// time estimate. Reads application data only; no device contact.
    JobTimeHistory(NoArgs) = READ,
    /// Request Pause or Stop once on the active simulator processing attempt and epoch. No Start,
    /// retry, reconnect or physical admission is granted. A reply acknowledgement alone does not
    /// establish machine state.
    ProcessingCommand(ProcessingCommandArgs) = DEVICE.attached(),
    /// Request cancellation of the specified upload attempt and connection epoch, including after
    /// document edits. Cancellation concerns transfer, not a verified physical stop or rollback.
    CancelUpload(AttemptArgs) = DEVICE.attached(),
    /// Stage one immutable plain-text frame candidate from the attached current document and
    /// explicit selection, speed, return XY and caller-declared position provenance. This is not
    /// read-only because it replaces staged candidate state. Current evidence is synthetic-only; no
    /// firmware or physical framing qualification is implied.
    PrepareFrameCandidate(PrepareFrameArgs) = EDIT.guarded().attached(),
    /// Stage one immutable plain-text frame candidate from the attached current document, explicit
    /// selection and speed, and a retained-owner frame-position observation ID plus expected
    /// connection epoch. Return XY is derived from that cached observation; this does not move the
    /// machine or authorize motion. A separate local attended arm is still required; current
    /// evidence is synthetic-only and does not imply firmware or physical framing qualification.
    PrepareObservedFrameCandidate(PrepareObservedFrameArgs) = EDIT.guarded().attached(),
    /// Stage one immutable zero-power, one-cycle frame candidate for all vector leaves of the
    /// guarded document. Uses only the original retained position observation and owner epoch; no
    /// caller subset or return coordinates. Replaces staged candidate state without changing
    /// document/history or sending device traffic. Grants no local attended review, Arm or motion
    /// authority.
    PrepareObservedWholeDesignFrameCandidate(PrepareObservedWholeFrameArgs) = EDIT.guarded().attached(),
    /// Stage one immutable zero-power one-cycle frame of output-enabled artwork using explicit
    /// auto_regions or one_frame mode and gap. Derives numbered regions from analytic artwork
    /// bounds and return XY from a fresh retained-owner observation. Requires source/revision/epoch
    /// guards. No device send or motion authority; replaces staged candidate only. Multi-region
    /// behavior is modelled software, not physical qualification.
    PrepareObservedRegionalFrameCandidate(PrepareObservedRegionalFrameArgs) = EDIT.guarded().attached(),
    /// Read the exact UTF-8 program and summary from the guarded immutable frame candidate, without
    /// recompiling. Requires matching candidate/source and current retained position owner when
    /// observed. No device traffic, local review, Arm or motion authority; physical sequence
    /// remains unverified.
    GetFrameCandidateProgram(CandidateArgs) = PEEK.guarded().attached(),
    /// Read the current immutable frame candidate summary with document/revision and retained
    /// observation freshness guards. Null only when absent; stale candidates are refused. No
    /// compilation, device traffic, review or motion authority.
    FrameCandidateSummary(NoArgs) = PEEK.guarded().attached(),
    /// Discard only the exact staged frame candidate with document/revision guards. Rejects stale
    /// candidates and admitted active attempts, which require Stop or Cancel. Clears
    /// preparation/review only; no device traffic or document history change.
    DiscardFrameCandidate(CandidateArgs) = EDIT.guarded().attached(),
    /// Begin one attended frame attempt for the staged candidate and explicit connection epoch
    /// through the retained owner. Does not accept raw G-code or paths. Current qualification is
    /// synthetic-only; configuration acknowledgement leaves execution unknown.
    BeginFrame(BeginFrameArgs) = DEVICE_DESTRUCTIVE.guarded().attached(),
    /// Configure one zero-power, single-cycle whole-design frame from the guarded staged candidate
    /// on the connected supported device. Revalidates device identity, idle/homing state and
    /// retained position; accepts no raw commands or coordinates. Configuration may begin motion
    /// immediately; use Stop to end framing; only fresh idle readback permits connection reuse. No
    /// laser firing or successful physical traversal is implied.
    BeginOrdinaryFrame(BeginFrameArgs) = DEVICE_DESTRUCTIVE.guarded().attached(),
    /// Upload and configure the guarded ordinary candidate on the supported trusted device,
    /// retaining the connection for task-bound processing monitoring. Requires current connected
    /// calibration, Distance, document and owner; accepts no raw G-code, caller calibration or
    /// physical-review assertions. Start and Continue use the physical device button. Configuration
    /// is not execution or completion.
    BeginOrdinaryProcess(BeginFrameArgs) = DEVICE_DESTRUCTIVE.guarded().attached(),
    /// Read the attached owner's cached frame attempt, byte-transfer progress and outcome.
    /// Configuration acknowledgement does not prove execution; Stop acknowledgement does not prove
    /// physical rest.
    FrameStatus(NoArgs) = READ.attached(),
    /// Request one Stop for the specified active frame attempt and connection epoch through the
    /// retained owner. This remains a machine-affecting, non-idempotent action; acknowledgement
    /// does not prove physical rest.
    StopFrame(AttemptArgs<1>) = DEVICE.attached(),
    /// Cancel or abort transfer for the specified frame attempt and connection epoch. This is
    /// distinct from processing Stop and does not prove the frame has stopped or rolled back.
    CancelFrameTransfer(AttemptArgs<1>) = DEVICE.attached(),
    /// Read the attached app's fresh passive head position, or null when unavailable. No device
    /// request, motion, placement or homing authority; physical units and optical registration
    /// remain unqualified.
    HardwarePositionStatus(NoArgs) = READ.attached(),
    /// Read the attached owner's cached frame-position observation only; no device polling.
    /// Observed metadata does not establish readiness, homing, coordinate units or a framing
    /// permit.
    FramePositionStatus(NoArgs) = READ.attached(),
    /// Explicitly queue one bounded refresh of frame-position metadata using five sequential
    /// retained-owner reads. Returns observed metadata only; it does not establish readiness,
    /// homing, coordinate units or a framing permit, and cannot accept injected raw response, XY or
    /// hash values. This is a non-idempotent network exchange but grants no motion authority.
    RefreshFramePosition(ConnectionEpochArgs<1>) = REFRESH.attached(),
    /// Begin simulator-only Rectangle or Circle point capture on the shared retained instruction
    /// owner. Shape is optional and defaults to Rectangle. Requires current document
    /// identity/revision and connection epoch; no coordinate, endpoint, capability or owner can be
    /// supplied.
    MarkingBegin(MarkingBeginArgs) = DEVICE.guarded().attached(),
    /// Read the shared temporary marking draft, wire phase and confirmed session-only areas. No
    /// network request is sent.
    MarkingStatus(NoArgs) = READ.attached(),
    /// Remove only the latest temporary captured point from the guarded shared marking draft;
    /// artwork Undo and document history are unchanged.
    MarkingUndo(MarkingArgs) = EDIT.attached(),
    /// Request simulator-only End for a guarded two-point Rectangle or three-point Circle. Wait for
    /// Review acknowledgement before Done; this does not edit artwork or prove a physical area.
    MarkingEnd(MarkingArgs) = DEVICE.attached(),
    /// Confirm a reviewed Rectangle or Circle as a session-only area after End acknowledgement. No
    /// document geometry, Save data or history changes.
    MarkingDone(MarkingArgs) = EDIT.attached(),
    /// Cancel the guarded active simulator capture, or discard a reviewed, failed, or failed-ended
    /// draft. Explicit discard confirmation is required when points were captured; active
    /// cancellation may send one modelled network command.
    MarkingCancel(MarkingCancelArgs) = DEVICE.attached(),
    /// Read one confirmed session-only area by stable overlay ID and current overlay revision
    /// without changing it.
    MarkingPreview(OverlayArgs) = READ.attached(),
    /// Delete one confirmed session-only area by stable overlay ID and current overlay revision
    /// without editing artwork.
    MarkingDelete(OverlayArgs) = EDIT.attached(),
    /// Reserve normal M1 Mark Area on the current qualified instruction owner using exit then
    /// enter. Requires exact document and connection guards; shape is local preference. Replaces
    /// previous regions by default; include_existing=true explicitly adds to them.
    MarkAreaOpen(MarkAreaOpenArgs) = DEVICE.guarded().attached(),
    /// Restore validated passive Rectangle/Line geometry into a fresh offline attached session.
    /// Requires destination session/document/hash/revision guards. Does not restore device
    /// authority, history or a live marking draft.
    MarkAreaRecover(MarkAreaRecoveryArgs) = EDIT.guarded().attached(),
    /// Start local point capture for a chosen shape on the retained vendor reservation. Sends no
    /// vendor request.
    MarkAreaStart(MarkAreaShapeArgs) = EDIT.attached(),
    /// Select the shape during a zero-point Mark Area capture under exact marking revision and live
    /// owner guards. Sends no vendor request.
    MarkAreaSelectMode(MarkAreaShapeArgs) = EDIT.attached(),
    /// Read authoritative vendor Mark Area draft, regions, overlays, revisions and wire phase
    /// without a request.
    MarkAreaStatus(NoArgs) = READ.attached(),
    /// Undo one local captured point without changing artwork or sending a vendor request.
    MarkAreaUndo(MarkingArgs) = EDIT.attached(),
    /// End the current point capture at an operation-tagged boundary, append a source-accepted
    /// region or clear and warn, then resume capture automatically. Sends no vendor request.
    MarkAreaEnd(MarkingArgs) = EDIT.attached(),
    /// Confirm with zero temporary points, including an empty region set. Late boundary points keep
    /// capture active; publish replacement overlays only after acknowledged exit.
    MarkAreaDone(MarkingArgs) = DEVICE.attached(),
    /// Exit the vendor reservation and discard the guarded draft after acknowledgement. Captured
    /// data requires explicit discard.
    MarkAreaCancel(MarkingCancelArgs) = DEVICE.attached(),
    /// Select one reviewed region in the current Mark Area draft without editing artwork.
    MarkAreaSelectRegion(MarkAreaRegionArgs) = EDIT.attached(),
    /// Delete one reviewed region in the current draft under exact marking revision.
    MarkAreaDeleteRegion(MarkAreaRegionArgs) = EDIT.attached(),
    /// Read a committed session-only region under exact overlay revision.
    MarkAreaPreview(OverlayArgs) = READ.attached(),
    /// Delete a committed session-only region under exact overlay revision.
    MarkAreaDelete(OverlayArgs) = EDIT.attached(),
    /// Clear all committed session-only regions under exact overlay revision; refuses during active
    /// marking.
    MarkAreaClear(OverlayRevisionArgs) = EDIT.attached(),
    /// Read the attached session's accepted preparation Distance, revision and provenance locally.
    /// No arguments or device request.
    PreparationDistanceStatus(NoArgs) = READ.attached(),
    /// Commit one finite manual Distance in the local 0–33 mm range against exact document and
    /// preparation revisions. Overrides a pending automatic measurement; stale guards refuse.
    SetPreparationDistance(SetPreparationDistanceArgs) = EDIT.guarded().attached(),
    /// Start one automatic Distance attempt on the qualified attached M1 Ultra 20W owner, guarded
    /// by document, preparation revision and connection epoch. Recovers an interrupted reset
    /// through guarded homing before measurement. May move the head. Non-idempotent; admission is
    /// not measurement success.
    AutomaticDistanceBegin(DistanceDeviceArgs) = DEVICE.guarded().attached(),
    /// Home the qualified attached M1 Ultra 20W head after checking idle state and safety
    /// interlocks. Guarded by document, preparation revision and connection epoch. Moves the head
    /// and clears previous Distance and prepared jobs. Completion requires the device homing event
    /// and fresh readiness reads; admission is not completion. Observe automatic_distance_status.
    /// Non-idempotent.
    HomeDevice(DistanceDeviceArgs) = DEVICE.guarded().attached(),
    /// Move the qualified attached M1 Ultra 20W head by dx_mm/dy_mm (bed millimetres, Y towards the
    /// front) after the same idle and safety checks as Home. The target is computed from a fresh
    /// position read and must lie inside the 300 mm bed; an interrupted reset requires Home first.
    /// Keeps Distance; clears placement and prepared jobs. Completion requires settled position and
    /// idle reads; admission is not completion. Observe automatic_distance_status. Non-idempotent.
    JogDevice(JogDeviceArgs) = DEVICE.guarded().attached(),
    /// Read local shared automatic Distance phase, accepted value/provenance and wire owner
    /// snapshot. Terminal failure or unknown position is not a measured result.
    AutomaticDistanceStatus(NoArgs) = READ.attached(),
    /// Read the attached document's transient ordinary Process selection revision and accepted
    /// preparation Distance locally. No argument or device request.
    OrdinaryProcessContextStatus(NoArgs) = READ.attached(),
    /// Set typed ordinary Process material, accessory policy, placement and optional offline
    /// emitted routing start against exact document and selection revisions. Auto requires
    /// routing_start with kind offline_emitted and bounded integer x_um/y_um; observed_head is
    /// unsupported. A routing start is not an emitted move or live position authority. Legacy
    /// profile input remains supported. Source recommendations are an internal combined-default
    /// assumption, not installed-accessory detection. Distance is separate; this does not upload or
    /// start a device.
    SetOrdinaryProcessContext(SetOrdinaryProcessContextArgs) = EDIT.guarded().attached(),
    /// Atomically compile one ordinary Process candidate and path preview from the selected context
    /// and accepted shared Distance. Both selection and preparation revisions are guarded. On a
    /// supported connected physical device, reads current head calibration and compiles a bound
    /// calibrated candidate; otherwise prepares offline. Does not upload or start the device.
    PrepareOrdinaryProcess(PrepareOrdinaryProcessArgs) = DEVICE.guarded().attached(),
    /// Prepare a fresh review from the unchanged terminal attempt, refreshing connected physical
    /// calibration when applicable. Exact attempt, connection epoch, document, selection and
    /// accepted Distance remain guarded. This does not upload, configure or start a device.
    PrepareOrdinaryProcessAgain(PrepareOrdinaryProcessAgainArgs) = DEVICE.guarded().attached(),
    /// Read the attached session's bound ordinary Process estimate locally. Pending and unavailable
    /// remain distinct; this read neither changes a candidate nor contacts a device.
    OrdinaryProcessEstimateStatus(NoArgs) = READ.attached(),
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("properties" = {}, "required" = []))]
pub struct NoArgs {}

// Argument types. Each is strict: unknown fields are rejected.

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportMaterialCatalogueArgs {
    /// Local captured snapshot directory containing manifest.json, list and detail
    #[schemars(length(min = 1, max = 4096))]
    pub source_path: String,
    /// Explicit local destination cache file
    #[schemars(length(min = 1, max = 4096))]
    pub cache_path: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CataloguePathArgs {
    /// Existing local validated catalogue cache path
    #[schemars(length(min = 1, max = 4096))]
    pub path: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaterialSummaryArgs {
    #[schemars(range(min = 0))]
    pub material_id: i64,
    #[schemars(pattern(SHA256))]
    pub expected_snapshot_sha256: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaterialSearchArgs {
    #[serde(default)]
    #[schemars(length(max = 200))]
    pub query: String,
    #[serde(default)]
    #[schemars(range(max = 10_000))]
    pub offset: usize,
    #[schemars(range(min = 1, max = 50))]
    pub limit: usize,
    #[serde(default)]
    #[schemars(length(min = 1, max = 128))]
    pub category_code: Option<String>,
    #[serde(default)]
    #[schemars(length(min = 1, max = 128))]
    pub subcategory_code: Option<String>,
    #[serde(default)]
    #[schemars(length(min = 1, max = 128))]
    pub device_code: Option<String>,
    #[serde(default)]
    #[schemars(length(min = 1, max = 128))]
    pub head_code: Option<String>,
    #[serde(default)]
    #[schemars(length(min = 1, max = 128))]
    pub laser_source_code: Option<String>,
    #[serde(default)]
    #[schemars(length(min = 1, max = 128))]
    pub laser_power_code: Option<String>,
    #[serde(default)]
    #[schemars(length(min = 1, max = 128))]
    pub processing_mode: Option<String>,
    #[serde(default)]
    #[schemars(length(min = 1, max = 128))]
    pub processing_type: Option<String>,
    #[serde(default)]
    pub recent: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaterialRecipesArgs {
    #[schemars(range(min = 0))]
    pub material_id: i64,
    #[serde(default)]
    #[schemars(range(max = 100_000))]
    pub offset: usize,
    #[schemars(range(min = 1, max = 20))]
    pub limit: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplyMaterialRecipeArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    #[schemars(pattern(SHA256))]
    pub expected_catalogue_sha256: String,
    pub recipe_key: crate::material_catalogue::RecipeKey,
    #[schemars(range(min = 0))]
    pub variant_id: i64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UserRecipesArgs {
    /// List only starred recipes.
    #[serde(default)]
    pub favourites_only: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveUserRecipeArgs {
    pub details: crate::recipe_library::RecipeDetails,
    /// Objects whose shared active settings are saved. Give targets or settings.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Vec<SelectionTarget>", length(min = 1, max = MAX_TARGETS))]
    pub targets: Option<Vec<SelectionTarget>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "crate::recipe_library::RecipeSettings")]
    pub settings: Option<crate::recipe_library::RecipeSettings>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateUserRecipeArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    pub details: crate::recipe_library::RecipeDetails,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "crate::recipe_library::RecipeSettings")]
    pub settings: Option<crate::recipe_library::RecipeSettings>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeIdArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeFavouriteArgs {
    pub recipe: crate::recipe_library::RecipeRef,
    pub favourite: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplyUserRecipeArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    /// Objects to apply to; omit to apply to every object already using the recipe's process type.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Vec<SelectionTarget>", length(min = 1, max = MAX_TARGETS))]
    pub targets: Option<Vec<SelectionTarget>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScopeArgs {
    pub scope: OutputScope,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetVectorOperationArgs {
    #[schemars(range(min = 1))]
    pub shape_id: u64,
    pub operation: crate::material_context::VectorOperation,
    pub expected_selection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetTargetsVectorOperationArgs {
    #[schemars(length(min = 1))]
    pub targets: Vec<SelectionTarget>,
    pub operation: crate::material_context::VectorOperation,
    pub expected_selection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetFillSettingsArgs {
    #[schemars(range(min = 1))]
    pub shape_id: u64,
    pub settings: crate::material_context::FillSettings,
    pub expected_selection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PatchTargetsFillSettingsArgs {
    pub targets: Vec<SelectionTarget>,
    pub patch: crate::material_context::FillSettingsPatch,
    pub expected_selection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PatchTargetsFoilSettingsArgs {
    pub targets: Vec<SelectionTarget>,
    pub patch: crate::material_context::FoilSettingsPatch,
    pub expected_selection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetObjectStateArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectSameArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    pub property: crate::object_state::SameProperty,
    /// Optional guard: the selection epoch the targets were read at.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NameArgs {
    #[schemars(length(min = 1, max = 128))]
    pub name: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SheetArgs {
    #[schemars(range(min = 1))]
    pub sheet_id: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameSheetArgs {
    #[schemars(range(min = 1))]
    pub sheet_id: u64,
    #[schemars(length(min = 1, max = 128))]
    pub name: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveSheetArgs {
    #[schemars(range(min = 1))]
    pub sheet_id: u64,
    #[schemars(range(max = 99))]
    pub destination_index: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteSheetArgs {
    #[schemars(range(min = 1))]
    pub sheet_id: u64,
    #[serde(default)]
    pub confirm_populated: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LoadArgs {
    #[schemars(schema_with = "crate::document_schema::document")]
    pub document: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileArgs {
    /// Local filesystem path
    #[schemars(length(min = 1))]
    pub path: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrepareJobArgs<const DISTANCE: bool = false> {
    #[schemars(transform = require_distance::<DISTANCE>)]
    pub context: crate::job::PlanarJobContext,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrepareFramePlanArgs {
    /// Explicit offline document identity; not live session authority
    #[schemars(length(min = 1, max = 128))]
    pub document_id: String,
    pub revision: u64,
    #[schemars(
        length(min = 1, max = MAX_SHAPES),
        inner(range(min = 1)),
        extend("uniqueItems" = true)
    )]
    pub selected_ids: Vec<u64>,
    #[schemars(range(min = 80, max = 180))]
    pub speed_mm_s: u16,
    pub return_xy_mm: [f64; 2],
    /// Caller-declared offline provenance, not authenticated device evidence
    #[schemars(pattern("^[0-9A-Fa-f]{64}$"))]
    pub position_observation_sha256: String,
    #[schemars(range(min = 1))]
    pub position_observed_at_ms: u64,
    #[schemars(range(min = 1))]
    pub connection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlaybackControlArgs {
    #[schemars(length(min = 1))]
    pub expected_generation: String,
    pub expected_control_revision: u64,
    pub command: crate::playback::PlaybackCommand,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExportJobFormat {
    Gcode,
    TaskArchive,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportJobArgs {
    pub context: crate::job::PlanarJobContext,
    pub format: ExportJobFormat,
    /// Explicit output path, at most 4096 UTF-8 bytes.
    #[schemars(length(min = 1))]
    pub path: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SvgArgs {
    /// Inline SVG with one supported rectangle; bounded to 1 MiB UTF-8.
    #[schemars(length(min = 1))]
    pub svg: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BitmapFileArgs {
    /// Local PNG, JPEG or WebP path; maximum 4096 UTF-8 bytes.
    #[schemars(length(min = 1, max = 4096))]
    pub path: String,
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub width_mm: Option<f64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EngraveTargetsArgs {
    #[schemars(length(max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    pub settings: crate::raster::EngraveSettings,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetsQueryArgs {
    #[schemars(length(max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SvgDesignArgs {
    /// SVG shapes, paths with curves and arcs, groups, <use> clones and transforms, including root
    /// transforms; maximum 1 MiB. Text, images, CSS, clipping and filters are skipped or ignored
    /// and listed in the result's `warnings`; curve controls are retained.
    #[schemars(length(min = 1))]
    pub svg: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "crate::svg_import::SvgUnitProfile")]
    pub unit_profile: Option<crate::svg_import::SvgUnitProfile>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportSvgArgs {
    /// Local filesystem path
    #[schemars(length(min = 1))]
    pub path: String,
    /// Export only the selected objects.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub selection_only: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DesignFileArgs {
    /// Local filesystem path
    #[schemars(length(min = 1))]
    pub path: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "crate::svg_import::SvgUnitProfile")]
    pub unit_profile: Option<crate::svg_import::SvgUnitProfile>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectTargetsArgs {
    #[schemars(length(max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    pub change: crate::composition::SelectionChange,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClipboardExportArgs {
    #[schemars(length(max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    #[schemars(length(min = 1, max = 4096))]
    pub path: String,
    pub replace: bool,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClipboardCommitArgs {
    pub ticket: String,
    pub digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClipboardCancelArgs {
    pub ticket: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClipboardPasteArgs {
    #[schemars(length(min = 1, max = 4096))]
    pub path: String,
    pub placement: PastePlacement,
    pub expected_guard: ClipboardGuard,
}
/// Edit targets with an optional selection guard: when supplied, both the ordered
/// normalized targets and the epoch must still match.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetsArgs<const MIN: usize = 0> {
    #[schemars(length(min = MIN, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameObjectArgs {
    pub target: SelectionTarget,
    #[schemars(length(min = 1, max = 128))]
    pub name: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveObjectsArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    #[schemars(range(min = 1))]
    pub parent_group_id: Option<u64>,
    pub before: Option<SelectionTarget>,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranslateTargetsArgs {
    #[schemars(length(max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    pub delta_x: f64,
    pub delta_y: f64,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RotateTargetsArgs {
    #[schemars(length(max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    pub degrees: f64,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FlipTargetsArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    pub axis: crate::flip::FlipAxis,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CombineTargetsArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    pub operation: crate::path_ops::BooleanOperation,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OffsetTargetsArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    #[serde(default)]
    pub settings: crate::path_ops::OffsetSettings,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PositionTargetsArgs {
    #[schemars(length(max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    pub axis: crate::controller::PositionAxis,
    #[schemars(range(min = 0, max = 300))]
    pub value: f64,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReorderTargetsArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    pub operation: crate::layer_ordering::ReorderOperation,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AlignTargetsArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    /// What to align to: "selection" (default), "bed" (each target), "bed_as_one" (the targets
    /// move together as one block), or {"target": <one of the targets>}.
    #[serde(default)]
    pub relative_to: crate::alignment::AlignTo,
    pub mode: crate::alignment::AlignmentMode,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FitTargetsToBedArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DistributeTargetsArgs {
    #[schemars(length(min = 3, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    pub axis: crate::alignment::DistributeAxis,
    /// "gaps" (default) for equal gaps between edges, "centers" for equal centre spacing.
    #[serde(default)]
    pub spacing: crate::alignment::DistributeSpacing,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NestTargetsArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    /// The area to fill {x, y, width, height} in mm; omitted, the whole bed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<crate::composition::TargetBounds>,
    /// Gap between parts in mm (0-100, default 1); half of it is kept from the area's edges.
    #[serde(default = "default_nest_spacing")]
    pub spacing_mm: f64,
    /// Auto-Rotate: a part may turn when that places it better (default false).
    #[serde(default)]
    pub rotate: bool,
    /// "horizontal" (default) fills rows first, "vertical" fills columns first.
    #[serde(default)]
    pub direction: crate::nesting::NestDirection,
    /// "standard" (default, bounding boxes), "compact" (true outlines) or "matrix" (equal cells).
    #[serde(default)]
    pub mode: crate::nesting::NestMode,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
fn default_nest_spacing() -> f64 {
    1.
}
impl NestTargetsArgs {
    pub fn options(&self) -> crate::nesting::NestOptions {
        crate::nesting::NestOptions {
            area: self.area,
            spacing_mm: self.spacing_mm,
            rotate: self.rotate,
            direction: self.direction,
            mode: self.mode,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArrayTargetsArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    /// {"kind":"grid","columns","rows","x_spacing","y_spacing","spacing"} or
    /// {"kind":"circular","copies","center","start_degrees","end_degrees","rotate_copies"}.
    pub layout: crate::arrays::ArrayLayout,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResizeTargetsArgs {
    #[schemars(length(max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    /// New width in millimetres; omit to keep it (or scale it with height under lock_aspect).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub width: Option<f64>,
    /// New height in millimetres; omit to keep it (or scale it with width under lock_aspect).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub height: Option<f64>,
    /// Scale both sides by one factor; with both sizes given the larger relative change wins.
    #[serde(default)]
    pub lock_aspect: bool,
    /// The point of the selection box that stays put: a corner, a side middle or center.
    #[serde(default)]
    pub anchor: crate::handles::ResizeAnchor,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoundsTargetsArgs {
    #[schemars(length(max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    #[schemars(range(min = 0, max = 300))]
    pub x: f64,
    #[schemars(range(min = 0, max = 300))]
    pub y: f64,
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub width: f64,
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub height: f64,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OutputQueryArgs {
    #[schemars(length(max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    pub scope: OutputScope,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OutputSetArgs {
    #[schemars(length(max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    pub scope: OutputScope,
    pub enabled: bool,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetsLayerArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    /// Colour number, 1-16.
    #[schemars(range(min = 1, max = 16))]
    pub layer: u8,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveLayerArgs {
    /// Colour number, 1-16.
    #[schemars(range(min = 1, max = 16))]
    pub layer: u8,
    /// New place in the cut list, 0 first.
    pub position: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModeTargetsArgs {
    #[schemars(length(max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    pub mode: ProcessingMode,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SettingsTargetsArgs {
    #[schemars(length(max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    pub mode: ProcessingMode,
    pub settings: ProcessSettings,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PatchSettingsTargetsArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    pub mode: ProcessingMode,
    pub patch: crate::model::ProcessSettingsPatch,
    /// Optional selection guard. For edits both ordered normalized targets and epoch must match;
    /// for select_targets only the prior epoch is checked.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PasteProcessingSettingsArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
    pub expected_clipboard_generation: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanningKeysArgs {
    #[schemars(length(max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    #[schemars(range(min = i32::MIN, max = i32::MAX))]
    pub layer_id: i32,
    #[schemars(range(min = i32::MIN, max = i32::MAX))]
    pub priority_id: i32,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProcessingOrderingArgs {
    pub ordering: crate::model::ProcessingDocumentOrdering,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarqueeArgs {
    pub area: crate::controller::MarqueeArea,
    pub deep: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectionArgs {
    /// The target to select, or null to clear the selection.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schemars(schema_with = "nullable::<SelectionTarget>")]
    pub target: Option<SelectionTarget>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetArgs {
    pub target: SelectionTarget,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderCanvasArgs {
    /// Draw only these shapes or groups, framed to their bounds with a small margin.
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Option<Vec<SelectionTarget>>,
    /// Show this area instead, in millimetres.
    pub area: Option<crate::controller::MarqueeArea>,
    /// The picture's longer side in pixels.
    #[schemars(range(min = 64, max = 2048))]
    pub max_px: Option<u32>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MeasureArgs {
    /// Start point in millimetres; give with `to`, or give `ids` instead.
    pub from: Option<Point>,
    /// End point in millimetres.
    pub to: Option<Point>,
    /// Two shape ids, measured between their bounds centres.
    pub ids: Option<[u64; 2]>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PositionArgs {
    pub target: SelectionTarget,
    pub axis: crate::controller::PositionAxis,
    #[schemars(range(min = 0, max = 300))]
    pub value: f64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResizeTargetArgs {
    pub target: SelectionTarget,
    pub axis: crate::controller::SizeAxis,
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub value: f64,
    pub lock_aspect: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranslateTargetArgs {
    pub target: SelectionTarget,
    /// Horizontal movement in millimetres; may be negative.
    pub delta_x: f64,
    /// Vertical movement in millimetres; may be negative.
    pub delta_y: f64,
    /// Optional epoch from vector_state. When supplied, the selected target and epoch must
    /// still match.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupArgs {
    #[schemars(range(min = 1))]
    pub group_id: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupModeArgs {
    pub mode: ProcessingMode,
    #[schemars(range(min = 1))]
    pub group_id: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupSettingsArgs {
    pub settings: ProcessSettings,
    pub mode: ProcessingMode,
    #[schemars(range(min = 1))]
    pub group_id: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RectangleArgs {
    #[schemars(range(min = 0, max = 300))]
    pub x: f64,
    #[schemars(range(min = 0, max = 300))]
    pub y: f64,
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub width: f64,
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub height: f64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreatePrimitiveArgs {
    #[schemars(range(min = 0, max = 300))]
    pub x: f64,
    #[schemars(range(min = 0, max = 300))]
    pub y: f64,
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub width: f64,
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub height: f64,
    pub expected_selection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateRectangleArgs {
    #[schemars(range(min = 0, max = 300))]
    pub x: f64,
    #[schemars(range(min = 0, max = 300))]
    pub y: f64,
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub width: f64,
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub height: f64,
    /// Optional corners; omitted gives sharp corners.
    #[serde(default)]
    pub corners: crate::corners::RectangleCorners,
    pub expected_selection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetCornerRadiusArgs {
    #[schemars(length(min = 1, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    #[schemars(range(min = 0, max = 150))]
    pub radius: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<crate::corners::CornerStyle>,
    /// Optional selection guard: ordered normalized targets and epoch must match.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateLineArgs {
    #[schemars(transform = on_bed)]
    pub start: Point,
    #[schemars(transform = bed_offset)]
    pub end_point: Point,
    pub expected_selection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetPrimitiveCountArgs<const MIN: u8> {
    #[schemars(range(min = 1))]
    pub id: u64,
    /// Polygons have 3–60 sides, stars 5–60 points.
    #[schemars(range(min = MIN, max = 60))]
    pub count: u8,
    pub expected_selection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetStarInnerScaleArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    #[schemars(range(min = 0.001, max = 1.0))]
    pub inner_scale: f64,
    pub expected_selection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EllipseArgs {
    #[schemars(range(min = 0, max = 300))]
    pub x: f64,
    #[schemars(range(min = 0, max = 300))]
    pub y: f64,
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub width: f64,
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub height: f64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateMaterialTestGridArgs {
    #[serde(default)]
    pub grid: crate::material_test::MaterialTestGrid,
    /// Top-left of the whole grid, labels included, in millimetres.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Point", transform = on_bed)]
    pub position: Option<Point>,
    pub expected_selection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PathArgs {
    #[schemars(length(min = 2, max = 1024), transform = on_bed)]
    pub points: Vec<Point>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddTextArgs {
    pub spec: crate::text::TextSpec,
    pub placement: crate::text::TextPlacement,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TraceBitmapArgs {
    /// The image to trace.
    #[schemars(range(min = 1))]
    pub id: u64,
    #[serde(default)]
    pub options: crate::trace::TraceOptions,
    /// The desktop app traces off its UI thread and passes the result here,
    /// so the command only inserts it; never part of the CLI/MCP schema.
    #[serde(skip)]
    #[schemars(skip)]
    pub traced: Option<std::sync::Arc<crate::compound::CompoundOutline>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CropBitmapArgs {
    /// The image to crop.
    #[schemars(range(min = 1))]
    pub id: u64,
    #[serde(default)]
    pub rect: Option<crate::raster::PixelRect>,
    #[serde(default)]
    pub ratio: crate::raster::CropRatio,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClippingMaskArgs {
    /// The closed vector shape that clips; default the front-most targeted vector.
    #[serde(default)]
    #[schemars(range(min = 1))]
    pub mask: Option<u64>,
    /// The mask and the images and closed shapes it clips.
    #[schemars(length(min = 2, max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextIdArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextCsvArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    /// Local filesystem path of the CSV file
    #[schemars(length(min = 1))]
    pub path: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AdvanceTextVariablesArgs {
    #[serde(default = "one_copy")]
    pub by: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<u32>,
}
fn one_copy() -> i64 {
    1
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttachTextArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    /// The path or shape to run the text along.
    #[schemars(range(min = 1))]
    pub path_id: u64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct GenerateArgs {
    #[serde(flatten)]
    pub generator: crate::generators::Generator,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Point", transform = on_bed)]
    pub center: Option<Point>,
    /// Keep it inside this width and height (mm), centred on `center`, such
    /// as a marked area: a joint fit test lays its pieces out to fit.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "[f64; 2]")]
    pub area_mm: Option<[f64; 2]>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddCodeArgs {
    pub spec: crate::code::CodeSpec,
    #[schemars(transform = on_bed)]
    pub center: Point,
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub width_mm: f64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetCodeArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    pub spec: crate::code::CodeSpec,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetTextArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    pub spec: crate::text::TextSpec,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorPointArgs {
    /// The new node. The first node's point closes the path and finishes it.
    #[schemars(transform = on_bed)]
    pub point: Point,
    /// Outgoing handle from a click-drag: the node becomes a symmetric curve node whose
    /// incoming handle mirrors this one. Omit for a sharp node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<Point>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditPathArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    pub edit: crate::node_edit::PathEdit,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoundsArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    #[schemars(range(min = 0, max = 300))]
    pub x: f64,
    #[schemars(range(min = 0, max = 300))]
    pub y: f64,
    #[schemars(range(min = 0, max = 300))]
    pub width: f64,
    #[schemars(range(min = 0, max = 300))]
    pub height: f64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "u64")]
    pub expected_selection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RectangleWidthArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    #[schemars(range(max = 300), extend("exclusiveMinimum" = 0))]
    pub width: f64,
    /// True scales height proportionally from the top-left; false preserves height.
    pub lock_aspect: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RectangleCornerArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    #[schemars(range(min = 0, max = 300))]
    pub delta_x: f64,
    #[schemars(range(min = 0, max = 300))]
    pub delta_y: f64,
    pub lock_aspect: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IdArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScoreArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    pub settings: Option<crate::score::ScoreSettings>,
    pub translation: crate::score::PlanarTranslation,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScoreDocumentArgs {
    pub translation: crate::score::PlanarTranslation,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetScoreArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    pub settings: crate::score::ScoreSettings,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetProcessingModeArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    pub mode: ProcessingMode,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetProcessSettingsArgs {
    #[schemars(range(min = 1))]
    pub id: u64,
    pub mode: ProcessingMode,
    pub settings: ProcessSettings,
}

// Attached-session arguments.

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SwitchProjectArgs {
    #[schemars(length(min = 1))]
    pub document_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoverSnapshotArgs {
    /// A recovery copy id from list_recovery_snapshots.
    #[schemars(length(min = 1, max = 64))]
    pub id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DiscardRecoverySnapshotsArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 64))]
    pub ids: Option<Vec<String>>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutosaveArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 5, max = 600))]
    pub interval_s: Option<u32>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AppearanceArgs {
    pub appearance: crate::app_preferences::Appearance,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BedPhotoCornersArgs {
    pub bed_photo_corners: Option<crate::app_preferences::BedPhotoCorners>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SvgImportProfileArgs {
    pub svg_import_profile: crate::svg_import::SvgUnitProfile,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FontFavoriteArgs {
    pub family: String,
    pub favorite: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UseTemplateArgs {
    /// Template id, such as "coasters-round".
    pub id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunActionArgs {
    /// Action id from list_actions, such as "arrange.align_left".
    pub action: crate::keymap::Action,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShortcutArgs {
    pub action: crate::keymap::Action,
    /// Key chords such as "ctrl-shift-g" (modifiers ctrl, shift, alt, super); null restores the
    /// defaults.
    #[schemars(with = "Option<Vec<String>>")]
    pub keys: Option<Vec<crate::keymap::Chord>>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DisplayUnitsArgs {
    /// Canvas display only; canonical geometry and editable mm fields are unchanged.
    pub display_units: crate::app_preferences::DisplayUnits,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PanelLayoutArgs {
    pub layout: crate::panels::PanelLayout,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PanelArgs {
    pub panel: crate::panels::Panel,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MovePanelArgs {
    pub panel: crate::panels::Panel,
    pub target: crate::panels::Target,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveToolbarArgs {
    pub toolbar: crate::panels::Toolbar,
    pub place: crate::panels::ToolbarPlace,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnappingArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objects: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid: Option<bool>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GuidesArgs {
    #[schemars(length(max = crate::snapping::MAX_GUIDES))]
    pub guides: Vec<crate::snapping::Guide>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapPositionArgs {
    /// The objects being moved; they never snap to themselves.
    #[serde(default)]
    #[schemars(length(max = MAX_TARGETS))]
    pub targets: Vec<SelectionTarget>,
    /// Proposed top-left corner in millimetres.
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    #[schemars(range(min = 0.0))]
    pub width: f64,
    #[serde(default)]
    #[schemars(range(min = 0.0))]
    pub height: f64,
    #[schemars(range(min = 0.0, max = 100.0))]
    pub tolerance_mm: f64,
    /// Grid spacing to snap to, in millimetres; omitted means no grid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0.01))]
    pub grid_mm: Option<f64>,
    /// Ruler guides to snap to (an attached GUI's are in application_preferences).
    #[serde(default)]
    #[schemars(length(max = crate::snapping::MAX_GUIDES))]
    pub guides: Vec<crate::snapping::Guide>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TrimAtArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<u64>,
    pub x: f64,
    pub y: f64,
    #[serde(default = "default_trim_tolerance")]
    #[schemars(range(min = 0.0, max = 100.0))]
    pub tolerance_mm: f64,
}
fn default_trim_tolerance() -> f64 {
    0.5
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DiscoverDevicesArgs {
    pub expected_connection_epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<std::net::Ipv4Addr>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectDiscoveredDeviceArgs {
    #[schemars(length(min = 1, max = 128))]
    pub candidate_id: String,
    #[schemars(range(min = 1))]
    pub expected_discovery_generation: u64,
    pub expected_connection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TrustDiscoveredDeviceArgs {
    pub review_id: String,
    pub expected_discovery_generation: u64,
    pub expected_connection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfigureGuestDeviceArgs {
    #[serde(flatten)]
    pub setup: crate::device::GuestProfileSetup,
    pub expected_connection_epoch: u64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectDeviceArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_connection_epoch: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionEpochArgs<const MIN: u64 = 0> {
    #[schemars(range(min = MIN))]
    pub expected_connection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FirmwareBindingArgs {
    #[schemars(range(min = 1))]
    pub attempt_id: u64,
    #[schemars(range(min = 1))]
    pub profile_generation: u64,
    #[schemars(range(min = 1))]
    pub owner_token: u64,
    #[schemars(range(min = 1))]
    pub connection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetDeviceSettingArgs {
    pub expected_connection_epoch: u64,
    #[serde(flatten)]
    pub edit: crate::device_settings::DeviceSettingEdit,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadCandidateProvenanceArgs {
    #[schemars(length(min = 1, max = 128))]
    pub candidate_id: String,
    pub offset: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BeginUploadArgs {
    #[schemars(length(min = 1, max = 128))]
    pub candidate_id: String,
    pub expected_connection_epoch: u64,
    pub completion_policy: crate::transport::upload_session::CompletionPolicy,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProcessingCommandArgs {
    #[schemars(range(min = 1))]
    pub attempt_id: u64,
    #[schemars(range(min = 1))]
    pub expected_connection_epoch: u64,
    #[schemars(extend("enum" = ["pause", "stop"]))]
    pub command: String,
}
/// One upload or frame attempt on the connection that started it.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttemptArgs<const MIN_EPOCH: u64 = 0> {
    #[schemars(range(min = 1))]
    pub attempt_id: u64,
    #[schemars(range(min = MIN_EPOCH))]
    pub expected_connection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrepareFrameArgs {
    #[schemars(
        length(min = 1, max = MAX_SHAPES),
        inner(range(min = 1)),
        extend("uniqueItems" = true)
    )]
    pub selected_ids: Vec<u64>,
    #[schemars(range(min = 80, max = 180))]
    pub speed_mm_s: u16,
    pub return_xy_mm: [f64; 2],
    /// Caller-declared position provenance; not authenticated device evidence
    #[schemars(pattern("^[0-9A-Fa-f]{64}$"))]
    pub position_observation_sha256: String,
    #[schemars(range(min = 1))]
    pub position_observed_at_ms: u64,
    #[schemars(range(min = 1))]
    pub connection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrepareObservedFrameArgs {
    #[schemars(
        length(min = 1, max = MAX_SHAPES),
        inner(range(min = 1)),
        extend("uniqueItems" = true)
    )]
    pub selected_ids: Vec<u64>,
    #[schemars(range(min = 80, max = 180))]
    pub speed_mm_s: u16,
    #[schemars(length(min = 1, max = 128))]
    pub observation_id: String,
    #[schemars(range(min = 1))]
    pub expected_connection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrepareObservedWholeFrameArgs {
    #[schemars(range(min = 1))]
    pub expected_connection_epoch: u64,
    #[schemars(range(min = 80, max = 180))]
    pub speed_mm_s: u16,
    #[schemars(length(min = 1, max = 128))]
    pub observation_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrepareObservedRegionalFrameArgs {
    pub mode: crate::framing::FrameRegionMode,
    #[schemars(range(min = 0, max = 300))]
    pub gap_mm: f64,
    #[schemars(range(min = 80, max = 180))]
    pub speed_mm_s: u16,
    #[schemars(length(min = 1, max = 128))]
    pub observation_id: String,
    #[schemars(range(min = 1))]
    pub expected_connection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CandidateArgs {
    #[schemars(length(min = 1, max = 128))]
    pub candidate_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BeginFrameArgs {
    #[schemars(length(min = 1, max = 128))]
    pub candidate_id: String,
    #[schemars(range(min = 1))]
    pub expected_connection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarkingBeginArgs {
    #[schemars(range(min = 1))]
    pub expected_connection_epoch: u64,
    /// Rectangle or circle.
    #[serde(default, deserialize_with = "legacy_marking_shape")]
    #[schemars(extend("enum" = ["rectangle", "circle"]))]
    pub shape: crate::marking::MarkingShape,
}
fn legacy_marking_shape<'de, D>(deserializer: D) -> Result<crate::marking::MarkingShape, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use crate::marking::MarkingShape;
    match MarkingShape::deserialize(deserializer)? {
        shape @ (MarkingShape::Rectangle | MarkingShape::Circle) => Ok(shape),
        _ => Err(serde::de::Error::custom("unsupported legacy marking shape")),
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarkingArgs {
    #[schemars(length(min = 1, max = 128))]
    pub marking_id: String,
    pub expected_marking_revision: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarkingCancelArgs {
    #[schemars(length(min = 1, max = 128))]
    pub marking_id: String,
    pub expected_marking_revision: u64,
    pub discard: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OverlayArgs {
    #[schemars(length(min = 1, max = 160))]
    pub overlay_id: String,
    pub expected_overlay_revision: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OverlayRevisionArgs {
    pub expected_overlay_revision: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarkAreaOpenArgs {
    #[schemars(range(min = 1))]
    pub expected_connection_epoch: u64,
    #[serde(default)]
    pub include_existing: bool,
    #[serde(default)]
    pub shape: crate::marking::MarkingShape,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarkAreaRecoveryArgs {
    pub geometry: crate::mark_area_recovery::RecoveryGeometry,
    pub expected_session_id: String,
    #[schemars(pattern(SHA256))]
    pub expected_document_sha256: String,
    pub expected_marking_revision: u64,
    pub expected_overlay_revision: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarkAreaShapeArgs {
    #[schemars(length(min = 1, max = 128))]
    pub marking_id: String,
    pub expected_marking_revision: u64,
    pub shape: crate::marking::MarkingShape,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarkAreaRegionArgs {
    #[schemars(length(min = 1, max = 128))]
    pub marking_id: String,
    pub expected_marking_revision: u64,
    #[schemars(length(min = 1, max = 160))]
    pub region_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetPreparationDistanceArgs {
    #[schemars(range(min = 0, max = 33))]
    pub value_mm: f64,
    pub expected_preparation_revision: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DistanceDeviceArgs {
    pub expected_preparation_revision: u64,
    pub expected_connection_epoch: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JogDeviceArgs {
    pub expected_preparation_revision: u64,
    pub expected_connection_epoch: u64,
    #[schemars(range(min = -300, max = 300))]
    pub dx_mm: f64,
    #[schemars(range(min = -300, max = 300))]
    pub dy_mm: f64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetOrdinaryProcessContextArgs {
    pub selection: crate::process_preparation::OrdinaryProcessSelection,
    pub expected_selection_revision: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrepareOrdinaryProcessArgs {
    pub expected_selection_revision: u64,
    pub expected_preparation_revision: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrepareOrdinaryProcessAgainArgs {
    #[schemars(range(min = 1))]
    pub expected_attempt_id: u64,
    #[schemars(range(min = 1))]
    pub expected_connection_epoch: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_example_satisfies_its_schema_and_parses() {
        let mut failures = Vec::new();
        for spec in specs() {
            let example = spec.example();
            let mut found = Vec::new();
            problems(&spec.arguments, &example, "", &mut found);
            if let Err(error) = Command::parse(&spec.name, example.clone()) {
                found.push(error.message);
            }
            if !found.is_empty() {
                failures.push(format!("{} {}: {found:?}", spec.name, spec.arguments));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn bad_arguments_report_every_problem_at_once() {
        let error = Command::parse(
            "set_targets_vector_operation",
            json!({"targets":[{"kind":"shape"}],"operation":"melt","extra":1}),
        )
        .unwrap_err();
        assert_eq!(error.code, "invalid_arguments");
        for part in [
            "missing `targets[0].id`",
            "`operation` must be one of",
            "unknown `extra`",
            "missing `expected_selection_epoch`",
            "Example: {",
            "api schema set_targets_vector_operation",
        ] {
            assert!(error.message.contains(part), "{part}: {}", error.message);
        }
    }
}
