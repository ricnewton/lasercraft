//! Material library panel state: browsing, staged recipes and apply/preview requests.
use lasercraft_model::material_catalogue::RecipeKey;
use lasercraft_model::material_context::{
    ApplyCanvasMaterial, LaserModule, MaterialChoice, MaterialContext, MaterialIdentity,
    VariantChoice, VectorOperation,
};
use lasercraft_model::output::OutputScope;
use lasercraft_model::session_reply::{LiveReply, SessionMetadata};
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
    document: &lasercraft_model::model::Document,
    operation: VectorOperation,
) -> String {
    let key = match operation {
        VectorOperation::Info => return "Not sent to the laser".into(),
        VectorOperation::Score => "score",
        VectorOperation::Fill => "fill",
        VectorOperation::Cut => "cut",
        VectorOperation::Foil => "foil",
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
            VectorOperation::Foil => serde_json::to_value(binding.foil.settings).unwrap(),
            VectorOperation::Info => unreachable!("Info returned above"),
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
        || LaserModule::from_code(&k.laser_power_code).is_none()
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
    code: lasercraft_model::material_context::PrecautionCode,
) -> (&'static str, &'static str) {
    use lasercraft_model::material_context::PrecautionCode::*;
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
        SurfacePretreatment => (
            "Prepare the surface",
            "The material library recommends treating the surface before processing.",
        ),
        CloseToExhaust => (
            "Place close to the exhaust",
            "The material library recommends placing the material close to the exhaust.",
        ),
        AntiStaticCleaning => (
            "Antistatic cleaning",
            "The material library recommends antistatic cleaning.",
        ),
        ThickMetalRisk => (
            "Thick metal",
            "The material library flags a risk with thick metal.",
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
    /// Only this laser module's recipes are offered and applied.
    pub module: LaserModule,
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
                    .position(|row| self.row_operation(row) == Some(op)),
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
    /// The operation a recipe row sets on the chosen laser module.
    pub fn row_operation(&self, row: &Value) -> Option<VectorOperation> {
        operation(row).filter(|_| row["key"]["laser_power_code"] == self.module.code())
    }
    /// Switch modules: choices made for the other one no longer apply.
    pub fn select_module(&mut self, module: LaserModule) -> bool {
        if self.module == module {
            return false;
        }
        self.module = module;
        self.staged = None;
        self.clear_choices();
        true
    }
    pub fn stage_global(&mut self, index: usize) -> bool {
        let Some(row) = self.recipes.get(index) else {
            return false;
        };
        let Some(operation) = self.row_operation(row) else {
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
            laser_power_code: Some(self.module),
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

/// A catalogue setting row as one line.
pub fn variant_label(row: &Value) -> String {
    if row["settings"].is_null() {
        format!(
            "{} W · {} · Setting {}",
            row["key"]["laser_power_code"].as_str().unwrap_or("?"),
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
