use lasercraft::material_catalogue::RecipeKey;
use lasercraft::material_context::{
    ApplyCanvasMaterial, MaterialChoice, MaterialContext, MaterialIdentity, VariantChoice,
    VectorOperation,
};
#[cfg(test)]
use lasercraft::model::MaterialAssignment;
use lasercraft::output::OutputScope;
use lasercraft::session::{CommandRequest, LiveReply, SessionMetadata};
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq)]
pub struct StagedRecipe {
    pub snapshot: String,
    pub key: Value,
    pub variant_id: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterialName {
    pub snapshot: String,
    pub material_id: i64,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestKind {
    Status,
    Search,
    Recipes,
    Load,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterialOrigin {
    pub document_id: String,
    pub revision: u64,
    pub selection_epoch: u64,
    pub context_fingerprint: String,
}
impl MaterialOrigin {
    pub fn current(&self, metadata: &SessionMetadata, epoch: u64, fingerprint: &str) -> bool {
        self.document_id == metadata.document_id
            && self.revision == metadata.revision
            && self.selection_epoch == epoch
            && self.context_fingerprint == fingerprint
    }
    /// `arguments` always come from a serialized `ApplyCanvasMaterial`.
    pub fn request(&self, action: &str, arguments: Value) -> CommandRequest {
        CommandRequest {
            command: lasercraft::command::Command::parse(action, arguments)
                .expect("serialized canvas material arguments parse"),
            expected_document_id: Some(self.document_id.clone()),
            expected_revision: Some(self.revision),
            discard_document_id: None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionDisposition {
    CurrentSuccess,
    CurrentFailure,
    Obsolete,
}
/// The engine's plain sentences for what a material preview or apply changes.
pub fn changes(result: Option<&Value>) -> Option<String> {
    let changes: Vec<_> = result?["changes"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    (!changes.is_empty()).then(|| changes.join(" "))
}
pub fn applied_message(result: Option<&Value>) -> String {
    match changes(result) {
        Some(changes) => format!("Material applied. {changes}"),
        None => "Material applied".into(),
    }
}
pub fn completion_disposition(
    origin: &MaterialOrigin,
    reply: &LiveReply,
    current: &SessionMetadata,
    epoch: u64,
    fingerprint: &str,
    empty_selection: bool,
) -> CompletionDisposition {
    if !empty_selection
        || current.document_id != origin.document_id
        || epoch != origin.selection_epoch
    {
        return CompletionDisposition::Obsolete;
    }
    if reply.ok {
        let Some(result) = reply.result.as_ref() else {
            return CompletionDisposition::Obsolete;
        };
        let expected_revision = if result["changed"] == true {
            origin.revision.checked_add(1)
        } else {
            Some(origin.revision)
        };
        if reply.session.document_id == origin.document_id
            && Some(reply.session.revision) == expected_revision
            && current.revision == reply.session.revision
            && result["selection_epoch"].as_u64() == Some(epoch)
            && result["context_fingerprint"].as_str() == Some(fingerprint)
        {
            CompletionDisposition::CurrentSuccess
        } else {
            CompletionDisposition::Obsolete
        }
    } else if origin.current(current, epoch, fingerprint)
        && reply.session.document_id == origin.document_id
        && reply.session.revision == origin.revision
    {
        CompletionDisposition::CurrentFailure
    } else {
        CompletionDisposition::Obsolete
    }
}

/// Actual retained operation values, independent of the capability comparison.
pub fn current_settings(
    document: &lasercraft::model::Document,
    operation: VectorOperation,
) -> String {
    let key = match operation {
        VectorOperation::Score => "score",
        VectorOperation::Fill => "fill",
        VectorOperation::Cut => "cut",
    };
    let describe = |settings: &Value| {
        if settings.is_null() {
            return "—".to_string();
        }
        format!(
            "{}% · {} mm/s · {} pass",
            settings["power_percent"], settings["speed_mm_s"], settings["passes"]
        )
    };
    let values: Vec<Value> = document
        .processing_settings
        .iter()
        .map(|binding| match operation {
            VectorOperation::Score => serde_json::to_value(binding.score.settings).unwrap(),
            VectorOperation::Fill => serde_json::to_value(&binding.fill.settings).unwrap(),
            VectorOperation::Cut => serde_json::to_value(binding.cut.settings).unwrap(),
        })
        .collect();
    if let Some(first) = values.first() {
        if values.iter().all(|v| v == first) {
            describe(first)
        } else {
            "Varies by artwork".into()
        }
    } else {
        document
            .material_contexts
            .iter()
            .find(|c| c.scope == OutputScope::PRIMARY)
            .and_then(|c| c.defaults.as_ref())
            .and_then(|d| serde_json::to_value(d).ok())
            .map(|d| describe(&d[key]["settings"]))
            .unwrap_or_else(|| "—".into())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub current_one_click: bool,
    pub recommended_one_click: bool,
    pub effect_preview: bool,
}

pub fn operation(row: &Value) -> Option<VectorOperation> {
    let k: RecipeKey = serde_json::from_value(row["key"].clone()).ok()?;
    if k.device_code != "ZH009"
        || k.head_code != "LASER"
        || k.laser_source_code.as_deref() != Some("blue")
        || k.laser_power_code != "20"
        || k.processing_mode != "LASER_PLANE"
    {
        return None;
    }
    match k.processing_type.as_str() {
        "VECTOR_ENGRAVING" => Some(VectorOperation::Score),
        "FILL_VECTOR_ENGRAVING" => Some(VectorOperation::Fill),
        "VECTOR_CUTTING" => Some(VectorOperation::Cut),
        _ => None,
    }
}

/// Labels for the source-bound precaution codes accepted by the material controller.
pub fn precaution_label(
    code: lasercraft::material_context::PrecautionCode,
) -> (&'static str, &'static str) {
    use lasercraft::material_context::PrecautionCode::*;
    match code {
        PeelFilmBefore => (
            "Remove protective film",
            "Remove the protective film before processing.",
        ),
        MaterialMirror => (
            "Mirror material",
            "The material library flags a mirrored surface.",
        ),
        CleanAfter => (
            "Clean after processing",
            "The material library recommends cleaning after processing.",
        ),
        HighReflect => (
            "Reflective material",
            "The material library flags high reflectivity.",
        ),
        HighTransmit => (
            "Light-transmitting material",
            "The material library flags high light transmission.",
        ),
        Oxidation => (
            "Oxidation",
            "The material library flags possible oxidation.",
        ),
        HotSurfaceWarn => (
            "Hot surface",
            "The material surface may be hot after processing.",
        ),
        Flammable => (
            "Flammable material",
            "Monitor processing closely to prevent fire.",
        ),
        TurnOnAirPump => (
            "Turn on air assist (gas pump)",
            "The material library recommends air assist during processing.",
        ),
        OdorProtection => (
            "Odor protection",
            "The material library flags odor protection for this material.",
        ),
    }
}

/// Content identity for UI focus/scroll ownership; staged choices and async preview
/// state intentionally do not replace the controls the user is navigating.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavigationIdentity {
    digest: Option<String>,
    material_id: Option<i64>,
    query: String,
    category_code: Option<String>,
    subcategory_code: Option<String>,
    filters: [String; 5],
    material_offset: usize,
    recipe_offset: usize,
    recipes: Vec<Value>,
    origin: Option<MaterialOrigin>,
}

#[derive(Default)]
pub struct MaterialUi {
    pub open: bool,
    pub opening: bool,
    pub applying: bool,
    pub apply_on_preview: bool,
    /// A starred catalogue variant to select once its material's settings load.
    pub starred_variant: Option<i64>,
    pub origin: Option<MaterialOrigin>,
    pub choices: Vec<VariantChoice>,
    pub preview: Option<Value>,
    pub preview_arguments: Option<Value>,
    pub digest: Option<String>,
    pub generation: u64,
    pub busy: bool,
    pub message: String,
    pub query: String,
    pub recent: bool,
    pub categories: Vec<Value>,
    pub category_code: Option<String>,
    pub subcategory_code: Option<String>,
    pub expanded_category: Option<String>,
    pub filters: [String; 5], // device, head, power, process mode, process type
    pub material_offset: usize,
    pub material_total: usize,
    pub materials: Vec<Value>,
    pub material_id: Option<i64>,
    pub restore_on_search: Option<MaterialContext>,
    pub selected_identity: Option<MaterialIdentity>,
    pub recipe_offset: usize,
    pub recipe_total: usize,
    pub recipes: Vec<Value>,
    pub inspected_recipe: Option<usize>,
    pub staged: Option<StagedRecipe>,
    pub name_lookup_generation: u64,
    pub name_lookup_pending: Option<(String, i64, u64)>,
    pub name_lookup_failed: Option<(String, i64)>,
    pub material_name: Option<MaterialName>,
    /// The owner's recipes are listed instead of materials; `true` lists favourites only.
    pub user_view: Option<bool>,
    pub user_recipes: Vec<Value>,
    pub catalogue_favourites: Vec<Value>,
}

impl MaterialUi {
    pub fn select_category(&mut self, category: Option<String>, subtype: Option<String>) {
        self.recent = false;
        self.user_view = None;
        self.category_code = category;
        self.subcategory_code = subtype.filter(|_| self.category_code.is_some());
        self.material_offset = 0;
        self.clear_choices();
    }
    pub fn navigation_identity(&self) -> NavigationIdentity {
        NavigationIdentity {
            digest: self.digest.clone(),
            material_id: self.material_id,
            query: self.query.clone(),
            category_code: self.category_code.clone(),
            subcategory_code: self.subcategory_code.clone(),
            filters: self.filters.clone(),
            material_offset: self.material_offset,
            recipe_offset: self.recipe_offset,
            recipes: self.recipes.clone(),
            origin: self.origin.clone(),
        }
    }
    /// A missing operation stays the target even when this recipe page has no row
    /// for it. Navigation may reveal its heading; it must never select a substitute.
    pub fn first_required_setting(&self) -> Option<(VectorOperation, Option<usize>)> {
        self.material_id?;
        [
            VectorOperation::Score,
            VectorOperation::Fill,
            VectorOperation::Cut,
        ]
        .into_iter()
        .find(|op| !self.operation_chosen(*op))
        .map(|op| {
            (
                op,
                self.recipes
                    .iter()
                    .position(|row| operation(row) == Some(op)),
            )
        })
    }
    /// Presentation uses the same accepted request and live origin as Apply.
    pub fn ready_to_apply(&self, origin_current: bool) -> bool {
        self.open
            && self.origin.is_some()
            && !self.opening
            && !self.applying
            && !self.busy
            && origin_current
            && self.preview.is_some()
            && self
                .global_arguments()
                .is_some_and(|args| Some(&args) == self.preview_arguments.as_ref())
    }
    pub fn capabilities(
        &self,
        origin_current: bool,
        retained: Option<&MaterialIdentity>,
    ) -> Capabilities {
        let recommended_one_click =
            self.material_id.is_some() && self.ready_to_apply(origin_current);
        let preview_material = self.preview.as_ref().and_then(|p| {
            serde_json::from_value::<MaterialIdentity>(p["context"]["material"].clone()).ok()
        });
        Capabilities {
            current_one_click: recommended_one_click
                && retained.is_some()
                && retained == preview_material.as_ref(),
            recommended_one_click,
            // Ordinary toolpath preview does not implement material-effect preview.
            effect_preview: false,
        }
    }
    pub fn operation_chosen(&self, operation: VectorOperation) -> bool {
        self.choices.iter().any(|c| c.operation == operation)
    }
    pub fn choice_count(&self) -> usize {
        [
            VectorOperation::Score,
            VectorOperation::Fill,
            VectorOperation::Cut,
        ]
        .into_iter()
        .filter(|op| self.operation_chosen(*op))
        .count()
    }
    pub fn choice_status(&self, origin_current: bool) -> Option<String> {
        self.material_id?;
        if self.apply_on_preview || self.applying {
            return Some("Applying material presets…".into());
        }
        if self.ready_to_apply(origin_current) {
            return Some("Ready to apply".into());
        }
        Some(if self.busy {
            "Checking material settings…".into()
        } else {
            "Select Apply to use this material".into()
        })
    }
    pub fn close(&mut self) {
        self.open = false;
        self.opening = false;
        self.busy = false;
        self.generation = self.generation.wrapping_add(1);
        self.origin = None;
        self.restore_on_search = None;
        self.clear_choices();
    }
    pub fn clear_choices(&mut self) {
        self.apply_on_preview = false;
        self.starred_variant = None;
        self.choices.clear();
        self.preview = None;
        self.preview_arguments = None;
    }
    pub fn stage_global(&mut self, index: usize) -> bool {
        let Some(row) = self.recipes.get(index) else {
            return false;
        };
        let Some(operation) = operation(row) else {
            return false;
        };
        let Some(variant_id) = row["id"].as_i64() else {
            return false;
        };
        let Ok(recipe_key) = serde_json::from_value(row["key"].clone()) else {
            return false;
        };
        self.choices.retain(|c| c.operation != operation);
        self.choices.push(VariantChoice {
            operation,
            recipe_key,
            variant_id,
        });
        self.preview = None;
        self.preview_arguments = None;
        true
    }
    /// Reopen the authoritative material identity. Ordinary selection resolves
    /// presets in the core again, including materials without every operation.
    /// Apply still requires a fresh preview against the live document.
    pub fn restore_context(&mut self, context: MaterialContext) {
        self.clear_choices();
        self.material_id = context.material.as_ref().map(|material| material.id);
        self.selected_identity = context.material;
        let Some(material) = self.selected_identity.as_ref() else {
            return;
        };
        if self.digest.as_deref() != Some(material.catalogue_snapshot_sha256.as_str()) {
            self.message =
                "Load the matching material library to apply these settings again.".into();
        }
    }

    /// The previewed official settings that are listed on this page, as
    /// (operation label, recipe row index).
    pub fn default_variants(&self) -> Vec<(&'static str, usize)> {
        let Some(preview) = self
            .preview
            .as_ref()
            .filter(|preview| preview["context"]["material"]["id"].as_i64() == self.material_id)
        else {
            return Vec::new();
        };
        [("score", "Score"), ("fill", "Engrave"), ("cut", "Cut")]
            .into_iter()
            .filter_map(|(key, label)| {
                let provenance = &preview["context"]["defaults"][key]["origin"]["provenance"];
                let index = self.recipes.iter().position(|row| {
                    row["id"] == provenance["variant_id"] && row["key"] == provenance["recipe_key"]
                })?;
                Some((label, index))
            })
            .collect()
    }

    pub fn global_arguments(&self) -> Option<Value> {
        let origin = self.origin.as_ref()?;
        let (material_choice, expected_catalogue_sha256) = match self.material_id {
            Some(material_id) => (
                MaterialChoice::Catalogue { material_id },
                Some(self.digest.clone()?),
            ),
            None => (MaterialChoice::Unknown, None),
        };
        serde_json::to_value(ApplyCanvasMaterial {
            scope: OutputScope::PRIMARY,
            material_choice,
            explicit_variants: self.choices.clone(),
            expected_catalogue_sha256,
            expected_selection_epoch: origin.selection_epoch,
            expected_context_fingerprint: origin.context_fingerprint.clone(),
        })
        .ok()
    }
    pub fn observe_digest(&mut self, digest: Option<String>) -> bool {
        if self.digest == digest {
            return false;
        }
        self.generation = self.generation.wrapping_add(1);
        self.clear_choices();
        self.digest = digest;
        self.categories.clear();
        self.category_code = None;
        self.subcategory_code = None;
        self.expanded_category = None;
        self.materials.clear();
        self.material_total = 0;
        self.material_offset = 0;
        self.material_id = None;
        self.recipes.clear();
        self.inspected_recipe = None;
        self.recipe_total = 0;
        self.recipe_offset = 0;
        self.staged = None;
        self.busy = false;
        self.name_lookup_generation = self.name_lookup_generation.wrapping_add(1);
        self.name_lookup_pending = None;
        self.name_lookup_failed = None;
        self.material_name = None;
        true
    }

    pub fn begin_name_lookup(&mut self, snapshot: &str, material_id: i64) -> Option<u64> {
        if self.digest.as_deref() != Some(snapshot)
            || self
                .material_name
                .as_ref()
                .is_some_and(|name| name.snapshot == snapshot && name.material_id == material_id)
            || self
                .name_lookup_pending
                .as_ref()
                .is_some_and(|(digest, id, _)| digest == snapshot && *id == material_id)
            || self
                .name_lookup_failed
                .as_ref()
                .is_some_and(|(digest, id)| digest == snapshot && *id == material_id)
        {
            return None;
        }
        self.name_lookup_generation = self.name_lookup_generation.wrapping_add(1);
        let generation = self.name_lookup_generation;
        self.name_lookup_pending = Some((snapshot.to_owned(), material_id, generation));
        Some(generation)
    }

    pub fn accept_name_lookup(
        &mut self,
        generation: u64,
        snapshot: &str,
        material_id: i64,
        reply: &LiveReply,
    ) -> bool {
        if self.digest.as_deref() != Some(snapshot)
            || self.name_lookup_pending.as_ref()
                != Some(&(snapshot.to_owned(), material_id, generation))
        {
            return false;
        }
        self.name_lookup_pending = None;
        let result = reply.result.as_ref();
        let name = result
            .filter(|_| reply.ok)
            .filter(|value| {
                value["snapshot_sha256"] == snapshot && value["material"]["id"] == material_id
            })
            .and_then(|value| material_name(&value["material"]));
        if let Some(name) = name {
            self.material_name = Some(MaterialName {
                snapshot: snapshot.to_owned(),
                material_id,
                name,
            });
        } else {
            self.name_lookup_failed = Some((snapshot.to_owned(), material_id));
        }
        true
    }

    pub fn matching_name(&self, snapshot: &str, material_id: i64) -> Option<&str> {
        self.material_name
            .as_ref()
            .filter(|name| name.snapshot == snapshot && name.material_id == material_id)
            .map(|name| name.name.as_str())
    }

    pub fn next_request(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.busy = true;
        self.generation
    }

    pub fn accept(&mut self, generation: u64, kind: RequestKind, reply: &LiveReply) -> bool {
        if generation != self.generation {
            return false;
        }
        self.busy = false;
        if !reply.ok {
            self.message = reply
                .error
                .clone()
                .unwrap_or_else(|| "Material request failed".into());
            return true;
        }
        let Some(result) = reply.result.as_ref() else {
            return false;
        };
        if kind == RequestKind::Status || kind == RequestKind::Load {
            self.observe_digest(result["snapshot_sha256"].as_str().map(str::to_owned));
            self.message = if self.digest.is_some() {
                "Offline library ready".into()
            } else {
                "No library loaded".into()
            };
            return true;
        }
        if result["source"].is_string() {
            self.digest = result["snapshot_sha256"].as_str().map(str::to_owned);
        } else if result["snapshot_sha256"].as_str() != self.digest.as_deref() {
            return false;
        }
        self.message = result["message"].as_str().unwrap_or("").to_owned();
        match kind {
            RequestKind::Search => {
                self.categories = result["categories"].as_array().cloned().unwrap_or_default();
                // Pinned Studio sidebar order; unrecognized source categories follow.
                let order = [
                    "Wood", "Metal", "Plastic", "Vinyl", "Paper", "Silicone", "Rubber", "Leather",
                    "Stone", "Screen", "Glass", "Fabric", "Other",
                ];
                self.categories.sort_by_key(|category| {
                    order
                        .iter()
                        .position(|label| {
                            category["label"]
                                .as_str()
                                .is_some_and(|name| name.starts_with(label))
                        })
                        .unwrap_or(order.len())
                });
                self.material_total = result["total"].as_u64().unwrap_or(0) as usize;
                self.materials = result["materials"].as_array().cloned().unwrap_or_default();
                self.material_id = None;
                self.clear_choices();
                self.recipes.clear();
                self.inspected_recipe = None;
                self.staged = None;
            }
            RequestKind::Recipes => {
                if result["material_id"].as_i64() != self.material_id {
                    return false;
                }
                self.recipe_total = result["total"].as_u64().unwrap_or(0) as usize;
                self.recipes = result["recipes"].as_array().cloned().unwrap_or_default();
                self.inspected_recipe = None;
                self.staged = None;
            }
            _ => unreachable!(),
        }
        true
    }

    pub fn search_arguments(&self) -> Value {
        let mut args = json!({"query":self.query,"offset":self.material_offset,"limit":20,"recent":self.recent});
        if let Some(code) = &self.category_code {
            args["category_code"] = json!(code);
        }
        if let Some(code) = &self.subcategory_code {
            args["subcategory_code"] = json!(code);
        }
        for (name, value) in [
            "device_code",
            "head_code",
            "laser_power_code",
            "processing_mode",
            "processing_type",
        ]
        .into_iter()
        .zip(&self.filters)
        {
            if !value.is_empty() {
                args[name] = json!(value);
            }
        }
        args
    }

    #[cfg(test)]
    pub fn select_recipe(&mut self, index: usize) -> bool {
        self.staged = None;
        let Some(row) = self.recipes.get(index) else {
            return false;
        };
        self.inspected_recipe = Some(index);
        if !row["unsupported_reason"].is_null() || row["settings"].is_null() {
            return false;
        }
        let (Some(snapshot), Some(variant_id)) = (self.digest.clone(), row["id"].as_i64()) else {
            return false;
        };
        self.staged = Some(StagedRecipe {
            snapshot,
            key: row["key"].clone(),
            variant_id,
        });
        true
    }
}

#[cfg(test)]
fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("unknown")
}

/// A catalogue setting row as one line.
pub fn variant_label(row: &Value) -> String {
    if row["settings"].is_null() {
        format!(
            "20 W · {} · Setting {}",
            thickness_label(&row["key"]["thickness"]),
            row["id"]
        )
    } else {
        format!(
            "{}% · {} mm/s · {} pass · Setting {}",
            row["settings"]["power_percent"],
            row["settings"]["speed_mm_s"],
            row["settings"]["passes"],
            row["id"]
        )
    }
}

pub fn thickness_label(value: &Value) -> String {
    if value == "unspecified" {
        return "thickness unspecified".into();
    }
    value["source_decimal"]
        .as_str()
        .map_or_else(|| "thickness unspecified".into(), |n| format!("{n} mm"))
}

pub fn material_label(row: &Value) -> String {
    let name = material_name(row).unwrap_or_else(|| "Unnamed material".into());
    if row["thickness"]["source_decimal"]
        .as_str()
        .is_some_and(|thickness| name_contains_mm(&name, thickness))
    {
        name
    } else {
        format!("{name} · {}", thickness_label(&row["thickness"]))
    }
}

// Match only a delimited metric token. Never infer inches or rewrite a vendor name.
fn name_contains_mm(name: &str, thickness: &str) -> bool {
    let Ok(expected) = thickness.parse::<f64>() else {
        return false;
    };
    name.char_indices()
        .filter(|(_, ch)| ch.is_ascii_digit())
        .any(|(start, _)| {
            let before = name[..start].chars().next_back();
            if before.is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | '[')) {
                return false;
            }
            let rest = &name[start..];
            let end = rest
                .find(|c: char| !c.is_ascii_digit() && c != '.')
                .unwrap_or(rest.len());
            let Ok(number) = rest[..end].parse::<f64>() else {
                return false;
            };
            let Some(after) = rest[end..].trim_start().strip_prefix("mm") else {
                return false;
            };
            number == expected
                && after
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_whitespace() || matches!(c, ')' | ']'))
        })
}

fn material_name(row: &Value) -> Option<String> {
    row["names"]["en"]
        .as_str()
        .or_else(|| {
            row["names"]
                .as_object()
                .and_then(|names| names.values().find_map(Value::as_str))
        })
        .map(str::to_owned)
}

#[cfg(test)]
fn machine(code: &str) -> String {
    match code {
        "ZH009" => "M1 Ultra".into(),
        other => format!("Device {other}"),
    }
}
#[cfg(test)]
fn head(code: &str) -> String {
    match code {
        "LASER" => "Laser".into(),
        other => format!("Head {other}"),
    }
}
#[cfg(test)]
fn mode(code: &str) -> String {
    match code {
        "VECTOR_CUTTING" => "Cut".into(),
        "VECTOR_ENGRAVING" => "Score".into(),
        "FILL_VECTOR_ENGRAVING" => "Engrave".into(),
        other => format!("Process {other}"),
    }
}
#[cfg(test)]
fn source(code: Option<&str>) -> String {
    match code {
        Some("blue") => "Blue laser".into(),
        Some("infrared") => "Infrared laser".into(),
        Some(other) => format!("Source {other}"),
        None => "Source unspecified".into(),
    }
}
#[cfg(test)]
fn surface(code: &str) -> String {
    match code {
        "LASER_PLANE" => "Flat surface".into(),
        "RELIEF_PROCESS" => "Relief process".into(),
        other => format!("Mode {other}"),
    }
}
#[cfg(test)]
fn plan(code: Option<&str>) -> String {
    code.map_or_else(|| "No plan type".into(), |code| format!("Plan {code}"))
}
#[cfg(test)]
fn key_context(key: &RecipeKey, variant_id: i64) -> String {
    let thickness = serde_json::to_value(&key.thickness).unwrap_or(Value::Null);
    format!(
        "#{variant_id} · {} · {} · {} W · {} · {} · {} · {} · {}",
        machine(&key.device_code),
        head(&key.head_code),
        key.laser_power_code,
        source(key.laser_source_code.as_deref()),
        surface(&key.processing_mode),
        mode(&key.processing_type),
        plan(key.plan_type.as_deref()),
        thickness_label(&thickness)
    )
}

#[cfg(test)]
pub fn attribution_lines(entry: &MaterialAssignment, name: Option<&str>) -> (String, String) {
    let material = name.map_or_else(
        || format!("Material {}", entry.recipe_key.material_id),
        |name| format!("{name} (ID {})", entry.recipe_key.material_id),
    );
    (
        format!("{material} · Browse ⌄"),
        key_context(&entry.recipe_key, entry.variant_id),
    )
}
#[cfg(test)]
pub fn recipe_label(row: &Value) -> String {
    let Some(key) = serde_json::from_value::<RecipeKey>(row["key"].clone()).ok() else {
        return "Recipe identity unavailable".into();
    };
    let settings = &row["settings"];
    let support = row["unsupported_reason"].as_str().unwrap_or("Supported");
    let default = if row["is_default"] == true {
        " · source default"
    } else {
        ""
    };
    let settings = if settings.is_null() {
        "Settings unavailable".into()
    } else {
        format!(
            "{}% power · {} mm/s · {} {}",
            settings["power_percent"],
            settings["speed_mm_s"],
            settings["passes"],
            if settings["passes"] == 1 {
                "pass"
            } else {
                "passes"
            }
        )
    };
    format!(
        "{} · {settings}{default} · {support}",
        key_context(&key, row["id"].as_i64().unwrap_or(-1))
    )
}

#[cfg(test)]
pub fn recipe_details(row: &Value) -> String {
    let key = &row["key"];
    let exclusions = row["excluded_by_device_projection"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    format!(
        "Variant {} · source {} · mode {} · process {} · plan {} · excluded {}",
        row["id"],
        text(&key["laser_source_code"]),
        text(&key["processing_mode"]),
        text(&key["processing_type"]),
        text(&key["plan_type"]),
        if exclusions.is_empty() {
            "none"
        } else {
            &exclusions
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft::session::SessionMetadata;

    fn reply(value: Value) -> LiveReply {
        LiveReply {
            ok: true,
            result: Some(value),
            code: None,
            error: None,
            session: SessionMetadata {
                protocol_version: 1,
                session_id: String::new(),
                document_id: String::new(),
                active_sheet_id: 1,
                revision: 0,
                dirty: false,
                can_undo: false,
                can_redo: false,
                units: String::new(),
                path: None,
            },
        }
    }

    fn global_ui() -> MaterialUi {
        let mut ui = MaterialUi::default();
        ui.observe_digest(Some("a".repeat(64)));
        ui.open = true;
        ui.origin = Some(MaterialOrigin {
            document_id: "doc".into(),
            revision: 7,
            selection_epoch: 9,
            context_fingerprint: "b".repeat(64),
        });
        ui.material_id = Some(1137);
        ui.recipes = [("VECTOR_ENGRAVING",1087245),("FILL_VECTOR_ENGRAVING",1087246),("VECTOR_CUTTING",1087248)].into_iter().map(|(kind,id)| json!({"id":id,"key":{"material_id":1137,"device_code":"ZH009","head_code":"LASER","laser_source_code":"blue","laser_power_code":"20","processing_mode":"LASER_PLANE","processing_type":kind,"thickness":{"source_decimal":"3"},"plan_type":null},"settings":null,"unsupported_reason":"legacy executable projection"})).collect();
        ui
    }
    #[test]
    fn category_navigation_combines_search_resets_page_and_clears_on_snapshot_change() {
        let mut ui = global_ui();
        ui.query = "Birch".into();
        ui.material_offset = 40;
        ui.select_category(Some("Wood".into()), Some("PLYWOOD".into()));
        let args = ui.search_arguments();
        assert_eq!(args["query"], "Birch");
        assert_eq!(args["category_code"], "Wood");
        assert_eq!(args["subcategory_code"], "PLYWOOD");
        assert_eq!(args["offset"], 0);
        ui.select_category(Some("Metal".into()), None);
        assert!(ui.search_arguments().get("subcategory_code").is_none());
        ui.select_category(None, Some("PLYWOOD".into()));
        assert!(ui.search_arguments().get("category_code").is_none());
        assert!(ui.search_arguments().get("subcategory_code").is_none());
        ui.select_category(Some("Wood".into()), None);
        ui.observe_digest(Some("c".repeat(64)));
        assert!(ui.category_code.is_none());
        assert!(ui.categories.is_empty());
    }

    #[test]
    fn reopening_retains_material_for_automatic_resolution_without_preview_authority() {
        use lasercraft::material_context::{ProfileOrigin, RecipeProvenance, VectorAssignment};
        let mut ui = global_ui();
        let mut defaults = VectorAssignment::defaults(0);
        for (index, origin) in [
            &mut defaults.score.origin,
            &mut defaults.fill.origin,
            &mut defaults.cut.origin,
        ]
        .into_iter()
        .enumerate()
        {
            *origin = ProfileOrigin::OfficialRecipe {
                provenance: Box::new(RecipeProvenance {
                    recipe_key: serde_json::from_value(ui.recipes[index]["key"].clone()).unwrap(),
                    variant_id: ui.recipes[index]["id"].as_i64().unwrap(),
                    catalogue_snapshot_sha256: "a".repeat(64),
                    source_manifest_sha256: "b".repeat(64),
                    source_detail_sha256: "c".repeat(64),
                    recipe_sha256: "d".repeat(64),
                    excluded_by_device_projection: vec![],
                }),
            };
        }
        let context = MaterialContext {
            material: Some(MaterialIdentity {
                id: 1137,
                name: "Birch".into(),
                category: "Wood".into(),
                catalogue_snapshot_sha256: "a".repeat(64),
                source_manifest_sha256: "b".repeat(64),
                source_detail_sha256: "c".repeat(64),
            }),
            defaults: Some(defaults),
            ..MaterialContext::default()
        };
        ui.restore_context(context.clone());
        assert_eq!(ui.material_id, Some(1137));
        assert_eq!(ui.choice_count(), 0);
        assert_eq!(
            ui.global_arguments().unwrap()["explicit_variants"],
            json!([])
        );
        let mut partial = context.clone();
        partial.defaults.as_mut().unwrap().cut.origin = ProfileOrigin::Custom;
        ui.restore_context(partial);
        assert_eq!(ui.choice_count(), 0);
        assert!(ui.global_arguments().is_some());
        assert!(!ui.ready_to_apply(true));
        assert!(ui.preview_arguments.is_none());
        ui.digest = None;
        ui.restore_context(context.clone());
        assert_eq!(
            ui.material_id,
            Some(1137),
            "missing library must not select Unknown"
        );
        assert_eq!(ui.choice_count(), 0);
        assert!(ui.global_arguments().is_none());
        ui.digest = Some("e".repeat(64));
        ui.restore_context(context);
        assert_eq!(
            ui.material_id,
            Some(1137),
            "different snapshot must not select Unknown"
        );
        assert_eq!(ui.choice_count(), 0);
        assert!(!ui.ready_to_apply(true));
    }

    #[test]
    fn completion_requires_original_lineage_and_authoritative_accepted_state() {
        let ui = global_ui();
        let origin = ui.origin.unwrap();
        let mut accepted =
            reply(json!({"changed":true,"selection_epoch":9,"context_fingerprint":"new"}));
        accepted.session.document_id = "doc".into();
        accepted.session.revision = 8;
        let mut current = accepted.session.clone();
        let disposition =
            |reply: &LiveReply, metadata: &SessionMetadata, epoch, fingerprint: &str| {
                completion_disposition(&origin, reply, metadata, epoch, fingerprint, true)
            };
        assert_eq!(
            disposition(&accepted, &current, 9, "new"),
            CompletionDisposition::CurrentSuccess
        );
        current.document_id = "replacement".into();
        assert_eq!(
            disposition(&accepted, &current, 9, "new"),
            CompletionDisposition::Obsolete
        );
        current.document_id = "doc".into();
        current.revision = 9;
        assert_eq!(
            disposition(&accepted, &current, 9, "new"),
            CompletionDisposition::Obsolete
        );
        current.revision = 8;
        assert_eq!(
            disposition(&accepted, &current, 11, "new"),
            CompletionDisposition::Obsolete
        );
        assert_eq!(
            disposition(&accepted, &current, 9, "other"),
            CompletionDisposition::Obsolete
        );
        accepted.result.as_mut().unwrap()["changed"] = json!(false);
        accepted.session.revision = 7;
        current.revision = 7;
        assert_eq!(
            disposition(&accepted, &current, 9, "new"),
            CompletionDisposition::CurrentSuccess
        );
        accepted.ok = false;
        assert_eq!(
            disposition(&accepted, &current, 9, &"b".repeat(64)),
            CompletionDisposition::CurrentFailure
        );
        current.document_id = "replacement".into();
        assert_eq!(
            disposition(&accepted, &current, 9, &"b".repeat(64)),
            CompletionDisposition::Obsolete
        );
    }
    #[test]
    fn operation_summary_uses_actual_values_and_reports_mixed_artwork() {
        let mut controller = lasercraft::Controller::new();
        controller.add_rectangle(10., 10., 10., 10.).unwrap();
        assert_eq!(
            current_settings(controller.document(), VectorOperation::Score),
            "1.0% · 20.0 mm/s · 1 pass"
        );
        controller.add_rectangle(30., 10., 10., 10.).unwrap();
        let mut document = controller.document().clone();
        document.processing_settings[1].score.settings.power_percent = 50.;
        assert_eq!(
            current_settings(&document, VectorOperation::Score),
            "Varies by artwork"
        );
    }
    #[test]
    fn required_navigation_never_substitutes_an_available_operation_or_selects_a_row() {
        let mut ui = global_ui();
        assert_eq!(
            ui.first_required_setting(),
            Some((VectorOperation::Score, Some(0)))
        );
        assert!(ui.choices.is_empty());
        ui.stage_global(0);
        assert_eq!(
            ui.first_required_setting(),
            Some((VectorOperation::Fill, Some(1)))
        );
        ui.recipes.remove(1);
        assert_eq!(
            ui.first_required_setting(),
            Some((VectorOperation::Fill, None))
        );
        assert_eq!(ui.choice_count(), 1);
        ui = global_ui();
        for i in 0..3 {
            ui.stage_global(i);
        }
        assert_eq!(ui.first_required_setting(), None);
        ui.material_id = None;
        ui.clear_choices();
        assert_eq!(ui.first_required_setting(), None);
    }
    #[test]
    fn navigation_identity_survives_choices_and_preview_but_retires_replaced_content() {
        let mut ui = global_ui();
        let original = ui.navigation_identity();
        ui.stage_global(0);
        ui.busy = true;
        ui.generation += 1;
        ui.preview = Some(json!({"pending":"synthetic"}));
        assert_eq!(ui.navigation_identity(), original);
        ui.query = "Birch".into();
        assert_ne!(ui.navigation_identity(), original);
        ui.query.clear();
        ui.recipe_offset = 20;
        assert_ne!(ui.navigation_identity(), original);
        ui.recipe_offset = 0;
        ui.material_offset = 20;
        assert_ne!(ui.navigation_identity(), original);
        ui.material_offset = 0;
        ui.material_id = Some(42);
        assert_ne!(ui.navigation_identity(), original);
        ui.material_id = Some(1137);
        ui.digest = Some("c".repeat(64));
        assert_ne!(ui.navigation_identity(), original);
        ui.digest = Some("a".repeat(64));
        ui.recipes[0]["id"] = json!(77);
        assert_ne!(ui.navigation_identity(), original);
        ui.recipes[0]["id"] = json!(1087245);
        assert_eq!(ui.navigation_identity(), original);
        ui.origin = None;
        assert_ne!(ui.navigation_identity(), original);
    }
    #[test]
    fn capabilities_require_accepted_exact_current_request_and_retained_identity() {
        let mut ui = global_ui();
        assert_eq!(ui.choice_count(), 0);
        assert!(ui.choice_status(true).unwrap().contains("Select Apply"));
        ui.stage_global(0);
        assert!(ui.operation_chosen(VectorOperation::Score));
        assert!(!ui.operation_chosen(VectorOperation::Fill));
        assert!(ui.choice_status(true).unwrap().contains("Select Apply"));
        ui.stage_global(1);
        ui.stage_global(2);
        assert!(!ui.capabilities(true, None).recommended_one_click);
        ui.busy = true;
        assert!(
            ui.choice_status(true)
                .unwrap()
                .contains("Checking material settings…")
        );
        ui.busy = false;
        let identity = MaterialIdentity {
            id: 1137,
            name: "Birch".into(),
            category: "Wood".into(),
            catalogue_snapshot_sha256: "a".repeat(64),
            source_manifest_sha256: "c".repeat(64),
            source_detail_sha256: "d".repeat(64),
        };
        ui.preview = Some(json!({"context":{"material":identity}}));
        assert!(!ui.ready_to_apply(true));
        ui.preview_arguments = ui.global_arguments();
        assert_eq!(
            ui.capabilities(true, Some(&identity)),
            Capabilities {
                current_one_click: true,
                recommended_one_click: true,
                effect_preview: false
            }
        );
        assert!(ui.choice_status(true).unwrap().contains("Ready to apply"));
        assert!(!ui.capabilities(false, Some(&identity)).current_one_click);
        assert!(
            !ui.capabilities(false, Some(&identity))
                .recommended_one_click
        );
        let mut other = identity.clone();
        other.id = 42;
        assert!(!ui.capabilities(true, Some(&other)).current_one_click);
        other = identity.clone();
        other.source_detail_sha256 = "e".repeat(64);
        assert!(!ui.capabilities(true, Some(&other)).current_one_click);
        assert!(!ui.capabilities(true, None).current_one_click);
        ui.choices[0].variant_id += 1;
        assert!(!ui.ready_to_apply(true));
        ui.choices[0].variant_id -= 1;
        ui.digest = None;
        assert!(!ui.capabilities(true, Some(&identity)).current_one_click);
        ui.material_id = None;
        assert!(ui.choice_status(true).is_none());
        assert!(!ui.capabilities(true, Some(&identity)).recommended_one_click);
    }
    #[test]
    fn material_label_preserves_vendor_name_and_only_omits_matching_metric_token() {
        let label = |name: &str, thickness: Value| {
            material_label(&json!({"names":{"en":name},"thickness":thickness}))
        };
        for name in [
            "1/8\"(3mm) Birch Plywood",
            "Birch (3 mm)",
            "Birch 3.0 mm",
            "Birch ( 3 mm )",
        ] {
            assert_eq!(label(name, json!({"source_decimal":"3"})), name);
        }
        for name in [
            "Birch (13mm)",
            "Birch 0.3mm",
            "Birch x3mm",
            "Birch 3mmx",
            "Birch 1/8\"",
        ] {
            assert_eq!(
                label(name, json!({"source_decimal":"3"})),
                format!("{name} · 3 mm")
            );
        }
        assert_eq!(
            label("Birch (3mm)", json!({"source_decimal":"6"})),
            "Birch (3mm) · 6 mm"
        );
        assert_eq!(
            label("Unknown Material", json!("unspecified")),
            "Unknown Material · thickness unspecified"
        );
        assert_eq!(label("Birch", Value::Null), "Birch · thickness unspecified");
    }

    #[test]
    fn global_choices_keep_one_exact_variant_per_operation_and_keep_fill() {
        let mut ui = global_ui();
        let automatic: ApplyCanvasMaterial =
            serde_json::from_value(ui.global_arguments().unwrap()).unwrap();
        assert!(automatic.explicit_variants.is_empty());
        assert!(ui.stage_global(0));
        assert!(ui.stage_global(1));
        // Operations left unchosen take the material's defaults.
        assert_eq!(
            ui.global_arguments().unwrap()["explicit_variants"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(ui.stage_global(2));
        let args: ApplyCanvasMaterial =
            serde_json::from_value(ui.global_arguments().unwrap()).unwrap();
        assert_eq!(args.explicit_variants.len(), 3);
        assert_eq!(args.explicit_variants[1].operation, VectorOperation::Fill);
        assert_eq!(args.explicit_variants[1].variant_id, 1087246);
        assert_eq!(args.expected_selection_epoch, 9);
        assert!(ui.stage_global(0));
        assert_eq!(ui.choices.len(), 3);
        ui.recipes[1]["key"]["laser_power_code"] = json!("10");
        assert!(!ui.stage_global(1));
    }
    #[test]
    fn source_cache_and_cancel_never_retarget_staged_global_choice() {
        let mut ui = global_ui();
        let origin = ui.origin.clone().unwrap();
        let mut meta = reply(json!({})).session;
        meta.document_id = "doc".into();
        meta.revision = 7;
        assert!(origin.current(&meta, 9, &"b".repeat(64)));
        assert!(!origin.current(&meta, 11, &"b".repeat(64)));
        meta.revision = 8;
        assert!(!origin.current(&meta, 9, &"b".repeat(64)));
        meta.revision = 7;
        meta.document_id = "new".into();
        assert!(!origin.current(&meta, 9, &"b".repeat(64)));
        for i in 0..3 {
            assert!(ui.stage_global(i));
        }
        ui.preview_arguments = ui.global_arguments();
        ui.preview = Some(json!({"changed":true}));
        ui.observe_digest(Some("c".repeat(64)));
        assert!(ui.choices.is_empty());
        assert!(ui.preview.is_none());
        assert_eq!(ui.origin, Some(origin));
        ui.close();
        assert!(!ui.open);
        assert!(ui.origin.is_none());
        assert!(ui.global_arguments().is_none());
    }
    #[test]
    fn unknown_arguments_do_not_require_catalogue_or_selected_artwork() {
        let mut ui = global_ui();
        ui.material_id = None;
        ui.digest = None;
        let args: ApplyCanvasMaterial =
            serde_json::from_value(ui.global_arguments().unwrap()).unwrap();
        assert!(matches!(args.material_choice, MaterialChoice::Unknown));
        assert!(args.explicit_variants.is_empty());
        assert!(args.expected_catalogue_sha256.is_none());
        let request = ui
            .origin
            .as_ref()
            .unwrap()
            .request("apply_canvas_material", serde_json::to_value(args).unwrap());
        assert_eq!(request.expected_document_id.as_deref(), Some("doc"));
        assert_eq!(request.expected_revision, Some(7));
    }

    #[test]
    fn online_page_without_cache_and_detail_snapshot_are_admitted_by_generation() {
        let mut ui = MaterialUi::default();
        let generation = ui.next_request();
        assert!(ui.accept(
            generation,
            RequestKind::Search,
            &reply(json!({
                "source":"online", "snapshot_sha256":null,"total":1,"materials":[{"id":7}]
            }))
        ));
        assert_eq!(ui.materials.len(), 1);
        ui.material_id = Some(7);
        let generation = ui.next_request();
        assert!(ui.accept(generation, RequestKind::Recipes, &reply(json!({
            "source":"recent", "snapshot_sha256":"new-details", "material_id":7,"total":0,"recipes":[]
        }))));
        assert_eq!(ui.digest.as_deref(), Some("new-details"));
        assert_eq!(ui.material_id, Some(7));
        assert!(!ui.accept(
            generation.wrapping_sub(1),
            RequestKind::Search,
            &reply(json!({
                "source":"online","snapshot_sha256":null,"total":0,"materials":[]
            }))
        ));
        assert_eq!(ui.material_id, Some(7));
    }

    #[test]
    fn stale_pages_and_replacement_clear_staged_exact_recipe() {
        let mut ui = MaterialUi::default();
        ui.observe_digest(Some("a".into()));
        let old = ui.next_request();
        ui.observe_digest(Some("b".into()));
        assert!(!ui.accept(
            old,
            RequestKind::Search,
            &reply(json!({"snapshot_sha256":"a","total":1,"materials":[{"id":7}]}))
        ));
        assert!(ui.materials.is_empty());
        ui.material_id = Some(7);
        let generation = ui.next_request();
        let row = json!({"id":17,"key":{"material_id":7},"settings":{"power_percent":90},"unsupported_reason":null});
        assert!(ui.accept(
            generation,
            RequestKind::Recipes,
            &reply(json!({"snapshot_sha256":"b","material_id":7,"total":1,"recipes":[row]}))
        ));
        assert!(ui.select_recipe(0));
        assert_eq!(ui.staged.as_ref().unwrap().variant_id, 17);
        ui.observe_digest(Some("c".into()));
        assert!(ui.staged.is_none());
        assert!(ui.recipes.is_empty());
    }

    #[test]
    fn unsupported_recipe_cannot_stage() {
        let mut ui = MaterialUi::default();
        ui.observe_digest(Some("digest".into()));
        ui.recipes
            .push(json!({"id":3,"key":{},"settings":null,"unsupported_reason":"unsupported"}));
        assert!(!ui.select_recipe(0));
    }

    #[test]
    fn rows_are_readable_while_exact_identity_remains_in_details() {
        assert_eq!(
            material_label(&json!({"names":{"en":"Birch"},"thickness":{"source_decimal":"3"}})),
            "Birch · 3 mm"
        );
        let row = json!({"id":17,"key":{"material_id":7,"device_code":"ZH009","head_code":"LASER","laser_source_code":"blue","laser_power_code":"20","processing_mode":"LASER_PLANE","processing_type":"VECTOR_CUTTING","thickness":{"source_decimal":"3"},"plan_type":null},
            "settings":{"power_percent":90,"speed_mm_s":6,"passes":1},"is_default":true,"unsupported_reason":null,"excluded_by_device_projection":["minPower"]});
        let label = recipe_label(&row);
        assert!(label.contains(
            "#17 · M1 Ultra · Laser · 20 W · Blue laser · Flat surface · Cut · No plan type · 3 mm"
        ));
        assert!(label.contains("90% power · 6 mm/s · 1 pass"));
        assert!(label.contains("source default"));
        assert!(!label.contains("LASER_PLANE"));
        assert!(recipe_details(&row).contains("excluded minPower"));
        for (field, value) in [
            ("laser_source_code", json!("infrared")),
            ("processing_mode", json!("RELIEF_PROCESS")),
            ("plan_type", json!("OTHER")),
        ] {
            let mut alternate = row.clone();
            alternate["key"][field] = value;
            assert_ne!(recipe_label(&row), recipe_label(&alternate));
        }
        let mut same_variant = row.clone();
        same_variant["id"] = json!(18);
        assert_ne!(recipe_label(&row), recipe_label(&same_variant));
    }

    #[test]
    fn attributed_name_requires_matching_digest_and_exact_material() {
        let mut ui = MaterialUi::default();
        ui.observe_digest(Some("a".into()));
        let generation = ui.begin_name_lookup("a", 8).unwrap();
        assert!(ui.accept_name_lookup(generation, "a", 8, &reply(json!({"snapshot_sha256":"a","material":{"id":8,"names":{"en":"Birch"},"thickness":{"source_decimal":"3"}}}))));
        assert_eq!(ui.matching_name("a", 8), Some("Birch"));
        assert_eq!(ui.matching_name("a", 7), None);
        ui.observe_digest(Some("b".into()));
        assert_eq!(ui.matching_name("a", 8), None);
        assert!(ui.begin_name_lookup("a", 8).is_none());
        let stale = ui.begin_name_lookup("b", 8).unwrap();
        assert!(ui.accept_name_lookup(
            stale,
            "b",
            8,
            &reply(json!({"snapshot_sha256":"a","material":{"id":8,"names":{"en":"Wrong"}}}))
        ));
        assert!(ui.matching_name("b", 8).is_none());
    }
}
