//! Shared validated automation actions and bounded JSON-line input.
use crate::command::*;
use crate::material_catalogue::{Catalogue, MaterialRecord, RecipeVariant};
use crate::recipe_library::{RecipeLibrary, RecipeRef};
use crate::{Controller, ErrorCode, io as file_io};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{self, BufRead};
use std::path::Path;

pub mod sheets;

pub const MAX_LINE_BYTES: usize = 2_100_000;

#[derive(Clone, Debug)]
pub struct ActionError {
    pub code: &'static str,
    pub message: String,
}

impl ActionError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ActionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

pub type ActionResult<T> = Result<T, ActionError>;

/// The reply front ends read: the action's value or its refusal.
pub fn live_reply(
    result: ActionResult<Value>,
    session: lasercraft_model::session_reply::SessionMetadata,
) -> lasercraft_model::session_reply::LiveReply {
    let (ok, result, code, error) = match result {
        Ok(value) => (true, Some(value), None, None),
        Err(error) => (false, None, Some(error.code.into()), Some(error.message)),
    };
    lasercraft_model::session_reply::LiveReply {
        ok,
        result,
        code,
        error,
        session,
    }
}

impl<E: ErrorCode> From<E> for ActionError {
    fn from(error: E) -> Self {
        Self::new(error.code(), error.to_string())
    }
}

/// A plain invalid project document keeps its own message on the wire.
fn project<T>(result: Result<T, crate::project::ProjectError>) -> ActionResult<T> {
    result.map_err(|error| match error {
        crate::project::ProjectError::Document(error @ crate::model::DocumentError::Invalid(_)) => {
            error.into()
        }
        other => other.into(),
    })
}
/// An xTool Studio project, opened as a new unsaved project.
pub fn is_xs(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("xs"))
}
/// Open an xTool Studio `.xs` project into `controller`; returns notes on what was skipped.
pub fn open_xs_project(controller: &mut Controller, path: &str) -> ActionResult<Vec<String>> {
    project(controller.open_xs_project(&file_io::read_project(path)?))
}
/// The bed photo as replies show it: its stored size and marks.
fn bed_photo_reply(controller: &Controller, changed: bool) -> Value {
    let photo = controller.document().bed_photo.as_ref().map(|photo| {
        json!({
            "pixel_width": photo.asset.info.pixel_width,
            "pixel_height": photo.asset.info.pixel_height,
            "corners": photo.corners,
            "area": photo.area,
            "opacity": photo.opacity,
            "visible": !photo.hidden,
        })
    });
    json!({"changed": changed, "bed_photo": photo})
}

fn bitmap_path(path: &str) -> ActionResult<()> {
    if path.is_empty() || path.len() > 4096 {
        return Err(ActionError::new(
            "invalid_arguments",
            "Bitmap path must contain 1–4096 UTF-8 bytes",
        ));
    }
    Ok(())
}

fn composition_guard(
    controller: &Controller,
    targets: &[crate::composition::SelectionTarget],
    epoch: Option<u64>,
) -> ActionResult<()> {
    if let Some(epoch) = epoch {
        controller.check_composition_selection(targets, epoch)?;
    }
    Ok(())
}

fn selection_unchanged(controller: &Controller, epoch: Option<u64>) -> ActionResult<()> {
    if epoch.is_some_and(|epoch| epoch != controller.vector_state().selection_epoch) {
        return Err(ActionError::new(
            "selection_changed",
            "Selection changed before the objects were added",
        ));
    }
    Ok(())
}

fn measure(controller: &Controller, args: MeasureArgs) -> ActionResult<Value> {
    use crate::measure::{bounds_gap, measure};
    let ids = match args {
        MeasureArgs {
            from: Some(from),
            to: Some(to),
            ids: None,
        } => return Ok(json!(measure(from, to))),
        MeasureArgs {
            from: None,
            to: None,
            ids: Some(ids),
        } => ids,
        _ => {
            return Err(ActionError::new(
                "invalid_arguments",
                "Give from and to, or ids",
            ));
        }
    };
    let [from, to] =
        ids.map(|id| controller.target_bounds(crate::composition::SelectionTarget::Shape { id }));
    let (from, to) = (from?, to?);
    let centre = |b: &crate::composition::TargetBounds| crate::model::Point {
        x: b.x + b.width / 2.,
        y: b.y + b.height / 2.,
    };
    let (x, y) = bounds_gap(
        (from.x, from.y, from.width, from.height),
        (to.x, to.y, to.width, to.height),
    );
    let mut result = json!(measure(centre(&from), centre(&to)));
    result["gap"] = json!({"x": x, "y": y});
    Ok(result)
}

/// A PNG of the active sheet, base64 in `png_base64` (MCP returns it as image content).
fn render_canvas(controller: &Controller, args: RenderCanvasArgs) -> ActionResult<Value> {
    use crate::composition::TargetBounds;
    use base64::Engine as _;
    let invalid = |message: &str| ActionError::new("invalid_arguments", message);
    let max_px = args.max_px.unwrap_or(1024);
    if !(64..=2048).contains(&max_px) {
        return Err(invalid("max_px must be from 64 to 2048"));
    }
    let document = controller.document();
    let only = args
        .targets
        .as_deref()
        .map(|targets| crate::composition::resolve_targets(document, targets))
        .transpose()?;
    let view = match (args.area, &args.targets) {
        (Some(area), _) => TargetBounds {
            x: area.min.x,
            y: area.min.y,
            width: area.max.x - area.min.x,
            height: area.max.y - area.min.y,
        },
        (None, Some(targets)) => {
            let b = controller.targets_bounds(targets)?;
            let margin = (b.width.max(b.height) * 0.05).max(1.);
            TargetBounds {
                x: b.x - margin,
                y: b.y - margin,
                width: b.width + 2. * margin,
                height: b.height + 2. * margin,
            }
        }
        (None, None) => TargetBounds {
            x: 0.,
            y: 0.,
            width: document.width_mm,
            height: document.height_mm,
        },
    };
    let corners = [view.x, view.y, view.x + view.width, view.y + view.height];
    if !corners
        .iter()
        .all(|mm| mm.is_finite() && mm.abs() <= 10_000.)
        || view.width < 0.1
        || view.height < 0.1
    {
        return Err(invalid(
            "area needs min below max by at least 0.1 mm, within 10 m of the origin",
        ));
    }
    let picture = crate::picture::render(document, view, only.as_deref(), max_px);
    Ok(json!({
        "png_base64": base64::engine::general_purpose::STANDARD.encode(&picture.png),
        "width_px": picture.width,
        "height_px": picture.height,
        "view_mm": view,
    }))
}

fn bounded_text(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

fn bounded_names(record: &MaterialRecord) -> Value {
    let names = record
        .raw_detail
        .get("name")
        .or_else(|| record.raw_list.get("name"));
    let mut output = serde_json::Map::new();
    if let Some(names) = names.and_then(Value::as_object) {
        for (language, name) in names.iter().take(8) {
            if let Some(name) = name.as_str() {
                output.insert(bounded_text(language, 16), json!(bounded_text(name, 160)));
            }
        }
    }
    Value::Object(output)
}

fn material_category_code<'a>(record: &'a MaterialRecord, key: &str) -> Option<&'a str> {
    [&record.raw_list, &record.raw_detail]
        .into_iter()
        .find_map(|source| {
            source
                .get(key)
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty() && *v != "/")
        })
}

fn category_label(code: &str) -> String {
    code.split('_')
        .map(|word| {
            if word.len() <= 3 {
                return word.to_owned();
            }
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                format!("{}{}", first.to_uppercase(), chars.as_str().to_lowercase())
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn material_categories(catalogue: &Catalogue) -> Vec<Value> {
    let mut categories =
        std::collections::BTreeMap::<String, std::collections::BTreeSet<String>>::new();
    for record in &catalogue.materials {
        if let Some(code) = material_category_code(record, "categoryCode") {
            if code.len() > 128 {
                continue;
            }
            let children = categories.entry(code.to_owned()).or_default();
            if let Some(child) =
                material_category_code(record, "secondCategoryCode").filter(|c| c.len() <= 128)
            {
                children.insert(child.to_owned());
            }
        }
    }
    categories.into_iter().map(|(code, children)| json!({
        "label":category_label(&code),"code":code,
        "subcategories":children.into_iter().map(|code| json!({"label":category_label(&code),"code":code})).collect::<Vec<_>>()
    })).collect()
}

fn material_summary(record: &MaterialRecord) -> Value {
    let category = record
        .raw_detail
        .get("categoryCode")
        .or_else(|| record.raw_list.get("categoryCode"))
        .or_else(|| record.raw_detail.get("category"))
        .or_else(|| record.raw_list.get("category"));
    let category = category
        .and_then(|value| {
            value
                .as_str()
                .or_else(|| value.get("code").and_then(Value::as_str))
        })
        .map(|s| bounded_text(s, 80));
    json!({"id":record.id,"names":bounded_names(record),"category":category,"thumbnail_url":record.thumbnail_url(),
        "thickness":crate::material_catalogue::Thickness::from_source(&record.raw_detail["thickness"]).ok()})
}

fn user_recipe(library: &RecipeLibrary, id: u64) -> ActionResult<Value> {
    let recipe = library.recipe(id)?;
    Ok(
        json!({"id":recipe.id,"details":recipe.details,"process":recipe.process,
        "favourite":library.is_favourite(&RecipeRef::User { id })}),
    )
}

/// Saved recipes, favourites first, and starred catalogue recipes with their
/// material when the loaded catalogue has it.
fn user_recipes(controller: &Controller, favourites_only: bool) -> ActionResult<Value> {
    let library = controller.recipe_library()?;
    let recipes = library
        .listed(favourites_only)
        .into_iter()
        .map(|recipe| user_recipe(&library, recipe.id))
        .collect::<ActionResult<Vec<_>>>()?;
    let catalogue = controller
        .material_catalogue()
        .map(|(catalogue, _)| catalogue);
    let catalogue_favourites: Vec<Value> = library
        .favourites()
        .iter()
        .filter_map(|favourite| match favourite {
            RecipeRef::Catalogue {
                material_id,
                variant_id,
            } => Some(json!({"material_id":material_id,"variant_id":variant_id,
                "material":catalogue.and_then(|c| c.material(*material_id)).map(material_summary)})),
            RecipeRef::User { .. } => None,
        })
        .collect();
    Ok(json!({"recipes":recipes,"catalogue_favourites":catalogue_favourites}))
}

fn catalogue_status(catalogue: &Catalogue, digest: &str) -> Value {
    let source = &catalogue.provenance;
    let query = serde_json::to_vec(&source.request)
        .ok()
        .filter(|bytes| bytes.len() <= 2048)
        .map(|_| source.request.clone());
    let query_omitted = query.is_none();
    json!({"loaded":true,"snapshot_sha256":digest,
        "app_version":bounded_text(&source.app_version,128),
        "extension_version":bounded_text(&source.extension_version,128),
        "source_manifest_sha256":bounded_text(&source.source_manifest_sha256,64),
        "complete_for_query":source.complete_for_query,"query":query,
        "query_omitted":query_omitted,
        "material_count":source.material_count,"recipe_count":source.recipe_count})
}

fn recipe_summary(variant: RecipeVariant) -> ActionResult<Value> {
    let key = &variant.key;
    if [
        &key.device_code,
        &key.head_code,
        &key.laser_power_code,
        &key.processing_mode,
        &key.processing_type,
    ]
    .into_iter()
    .any(|s| s.len() > 128)
        || key
            .laser_source_code
            .as_ref()
            .is_some_and(|s| s.len() > 128)
        || key.plan_type.as_ref().is_some_and(|s| s.len() > 128)
    {
        return Err(ActionError::new(
            "catalogue_entry_too_large",
            "Recipe identity field exceeds response limit",
        ));
    }
    let projection = &variant.projection;
    let fields = |values: &[String]| -> Vec<String> {
        values
            .iter()
            .take(32)
            .map(|s| bounded_text(s, 128))
            .collect()
    };
    Ok(
        json!({"id":variant.id,"key":key,"mode":projection.mode,"settings":projection.settings,
        "unmodelled_fields":fields(&projection.unmodelled_fields),
        "active_unmodelled_fields":fields(&projection.active_unmodelled_fields),
        "excluded_by_device_projection":fields(&projection.excluded_by_device_projection),
        "field_names_omitted":projection.unmodelled_fields.len()>32,
        "unsupported_reason":projection.unsupported_reason.as_deref().map(|s|bounded_text(s,512)),
        "is_default":variant.raw.get("isDefault").and_then(Value::as_bool) }),
    )
}

fn playback_error(error: crate::playback::PlaybackError) -> ActionError {
    ActionError::new(error.code, error.message)
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RasterPreparationSummary {
    pub object_count: usize,
    pub processed_pixel_count: u64,
    pub expanded_record_count: usize,
    pub processing_length_mm: f64,
    pub preprocess_policy: &'static str,
    pub scan_policy: &'static str,
    pub pitch_mm: f64,
    pub overscan_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FillPreparationSummary {
    pub source_id: u64,
    pub operation: crate::material_context::VectorOperation,
    pub settings: crate::material_context::FillSettings,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub pitch_mm: f64,
    pub overscan_mm: f64,
    pub scan_policy: &'static str,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VectorExecutionSummary {
    pub source_id: u64,
    pub contour_index: Option<u32>,
    /// Sampling of this source contour, distinct from planner qualification.
    pub sampling: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sampling_fallback_reason: Option<&'static str>,
}

/// Whole-plan counts remain complete when execution details are truncated.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct VectorSamplingSummary {
    pub native_uniform_contours: usize,
    pub native_spaced_contours: usize,
    pub independent_uniform_contours: usize,
    pub polyline_contours: usize,
    pub mixed_sampling_objects: usize,
    pub fallback_counts: std::collections::BTreeMap<&'static str, usize>,
}

fn vector_sampling_summary(
    plan: &crate::vector_planning::VectorExecutionPlan,
) -> VectorSamplingSummary {
    use crate::vector_planning::VectorSamplingProvenance;
    let mut summary = VectorSamplingSummary::default();
    let mut objects = std::collections::HashMap::<u64, (&'static str, bool)>::new();
    for record in &plan.records {
        match record.sampling_provenance {
            VectorSamplingProvenance::CanonicalWorldNativeUniformV1
            | VectorSamplingProvenance::CanonicalWorldNativeUniformV2 => {
                summary.native_uniform_contours += 1
            }
            VectorSamplingProvenance::CanonicalWorldNativeSpacedV1
            | VectorSamplingProvenance::CanonicalWorldNativeSpacedV2 => {
                summary.native_spaced_contours += 1
            }
            VectorSamplingProvenance::IndependentUniform256 { .. } => {
                summary.independent_uniform_contours += 1
            }
            VectorSamplingProvenance::Polyline => summary.polyline_contours += 1,
        }
        let sampling = record.sampling_provenance.summary();
        let entry = objects.entry(record.source_id).or_insert((sampling, false));
        entry.1 |= entry.0 != sampling;
        if let Some(reason) = record.sampling_provenance.fallback_reason() {
            *summary.fallback_counts.entry(reason).or_default() += 1;
        }
    }
    summary.mixed_sampling_objects = objects.values().filter(|(_, mixed)| *mixed).count();
    summary
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JobPreparationSummary {
    pub output_scope: crate::output::OutputScope,
    pub context: crate::job::PlanarJobContext,
    pub object_count: usize,
    pub object_pass_count: u64,
    /// Logical source-object storage order, first 256 objects only
    /// (`object_count` has the total); contour execution may interleave objects.
    pub ordered_object_ids: Vec<u64>,
    pub vector_execution_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vector_sampling: Option<VectorSamplingSummary>,
    /// First 64 runs only; the complete plan remains in the prepared job.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vector_execution_order: Vec<VectorExecutionSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raster: Option<RasterPreparationSummary>,
    /// Qualified retained vector Fill, never reported as Score or bitmap
    /// artwork. First 16 Fill objects only; `fill_count` has the total.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fill: Vec<FillPreparationSummary>,
    pub fill_count: usize,
    pub processing_length_mm: f64,
    pub ordering: crate::model::ProcessingDocumentOrdering,
    /// Qualification of the actual emitted route, including explicit preservation.
    pub vector_plan_qualification: &'static str,
    pub repeat_order: crate::processing::ProcessingRepeatOrder,
    pub max_curve_deviation_mm: Option<f64>,
    pub gcode_bytes: usize,
    pub gcode_sha256: String,
    pub machine_sequence_verified: bool,
    pub device_acceptance_verified: bool,
}

/// A safety bound; the lists in the summary are capped so a real job stays
/// well under it.
pub const MAX_JOB_SUMMARY_BYTES: usize = 64 * 1024;
const SUMMARY_OBJECT_IDS: usize = 256;
const SUMMARY_FILLS: usize = 16;
pub const MAX_JOB_EXPORT_PATH_BYTES: usize = 4096;

pub(crate) fn job_summary(
    job: &crate::job::PreparedPlanarJob,
) -> ActionResult<JobPreparationSummary> {
    let object_pass_count = job
        .processing
        .items
        .iter()
        .try_fold(0u64, |count, item| {
            count.checked_add(u64::from(item.passes()))
        })
        .ok_or_else(|| ActionError::new("validation_error", "Job pass count overflow"))?;
    let summary = JobPreparationSummary {
        output_scope: job.output_scope,
        context: job.context,
        object_count: job.processing.items.len(),
        object_pass_count,
        ordered_object_ids: job
            .processing
            .items
            .iter()
            .take(SUMMARY_OBJECT_IDS)
            .map(|item| item.id())
            .collect(),
        vector_execution_count: job
            .processing
            .vector_execution_plan
            .as_ref()
            .map_or(0, |plan| plan.runs.len()),
        vector_sampling: job
            .processing
            .vector_execution_plan
            .as_ref()
            .map(vector_sampling_summary),
        vector_execution_order: job.processing.vector_execution_plan.as_ref().map_or_else(
            Vec::new,
            |plan| {
                plan.runs
                    .iter()
                    .take(64)
                    .map(|run| {
                        let record = &plan.records[run.record_index];
                        VectorExecutionSummary {
                            source_id: record.source_id,
                            contour_index: record.original_contour_index,
                            sampling: record.sampling_provenance.summary(),
                            sampling_fallback_reason: record.sampling_provenance.fallback_reason(),
                        }
                    })
                    .collect()
            },
        ),
        fill_count: job
            .processing
            .items
            .iter()
            .filter(|item| matches!(item, crate::prepared_processing::PreparedItem::Fill(_)))
            .count(),
        fill: job
            .processing
            .items
            .iter()
            .filter_map(|item| {
                let crate::prepared_processing::PreparedItem::Fill(f) = item else {
                    return None;
                };
                Some(FillPreparationSummary {
                    source_id: f.source_id,
                    operation: f.operation,
                    settings: f.settings.clone(),
                    pixel_width: f.pixel_width,
                    pixel_height: f.pixel_height,
                    pitch_mm: f.pitch_mm,
                    overscan_mm: f.overscan_mm,
                    scan_policy: "regular_rectangle_z_mode_scalar_v2",
                })
            })
            .take(SUMMARY_FILLS)
            .collect(),
        raster: {
            let mut raster = None;
            for item in &job.processing.items {
                if let crate::prepared_processing::PreparedItem::Raster(item) = item {
                    let aggregate = raster.get_or_insert(RasterPreparationSummary {
                        object_count: 0,
                        processed_pixel_count: 0,
                        expanded_record_count: 0,
                        processing_length_mm: 0.0,
                        preprocess_policy: "grayscale_11_bit_drop4_vertical_fraction",
                        scan_policy: "grayscale_z_mode",
                        pitch_mm: item.scan.pitch_mm(),
                        overscan_mm: item.scan.overscan_mm(),
                    });
                    aggregate.object_count += 1;
                    aggregate.processed_pixel_count = aggregate
                        .processed_pixel_count
                        .checked_add(
                            u64::from(item.processed.width) * u64::from(item.processed.height),
                        )
                        .ok_or_else(|| {
                            ActionError::new("validation_error", "Raster pixel count overflow")
                        })?;
                    aggregate.expanded_record_count = aggregate
                        .expanded_record_count
                        .checked_add(item.scan.expanded_record_count())
                        .ok_or_else(|| {
                            ActionError::new("validation_error", "Raster record count overflow")
                        })?;
                    aggregate.processing_length_mm += item.processing_length_mm;
                    if !aggregate.processing_length_mm.is_finite() {
                        return Err(ActionError::new(
                            "validation_error",
                            "Raster length overflow",
                        ));
                    }
                }
            }
            raster
        },
        processing_length_mm: job.processing.total_processing_length_mm,
        ordering: job.processing.ordering,
        vector_plan_qualification: job.processing.vector_plan_qualification.summary(),
        repeat_order: job.processing.repeat_order,
        max_curve_deviation_mm: job
            .processing
            .items
            .iter()
            .filter_map(|item| item.max_curve_deviation())
            .reduce(f64::max),
        gcode_bytes: job.gcode.len(),
        gcode_sha256: format!("{:x}", Sha256::digest(job.gcode.as_bytes())),
        machine_sequence_verified: false,
        device_acceptance_verified: false,
    };
    let encoded = serde_json::to_vec(&summary)
        .map_err(|_| ActionError::new("internal_error", "Could not serialize job summary"))?;
    if encoded.len() > MAX_JOB_SUMMARY_BYTES {
        return Err(ActionError::new(
            "validation_error",
            "Job summary exceeds local 64 KiB limit",
        ));
    }
    Ok(summary)
}

pub(crate) fn prepare_action_job(
    controller: &Controller,
    context: crate::job::PlanarJobContext,
) -> ActionResult<crate::job::PreparedPlanarJob> {
    if controller.has_active_vector() {
        return Err(ActionError::new(
            "unfinished_vector",
            "Finish or discard the current Vector before preparing or exporting a job",
        ));
    }
    Ok(controller.prepare_job(context)?)
}

/// Shared strict Begin compiler for default actions and trusted per-Begin
/// Session visualization clocks. No clock can be supplied through JSON.
pub(crate) fn begin_prepared_preview(
    controller: &mut Controller,
    args: PrepareJobArgs<true>,
    time: Option<std::sync::Arc<dyn crate::playback::PlaybackTime>>,
) -> ActionResult<Value> {
    let snapshot = match time {
        Some(time) => controller.begin_prepared_preview_with_time(args.context, time),
        None => controller.begin_prepared_preview(args.context),
    }
    .map_err(playback_error)?;
    Ok(json!({"prepared_preview":snapshot}))
}

fn require_finished_vector(controller: &Controller) -> ActionResult<()> {
    if controller.has_unfinished_geometry() {
        Err(ActionError::new(
            "unfinished_vector",
            "Finish or discard the current Vector before saving, exporting, or previewing",
        ))
    } else {
        Ok(())
    }
}

/// Application-owned processing clipboard routes, shared by native and standalone adapters.
pub fn run_action_with_processing_clipboard(
    controller: &mut Controller,
    clipboard: &mut crate::processing_clipboard::ProcessingClipboard,
    command: Command,
) -> ActionResult<Value> {
    run_action_with_processing_clipboard_and_project_persistence(
        controller,
        clipboard,
        command,
        &file_io::FilesystemProjectPersistence,
    )
}

pub(crate) fn run_action_with_processing_clipboard_and_project_persistence(
    controller: &mut Controller,
    clipboard: &mut crate::processing_clipboard::ProcessingClipboard,
    command: Command,
    persistence: &dyn file_io::ProjectPersistence,
) -> ActionResult<Value> {
    match command {
        Command::ProcessingClipboardStatus(_) => Ok(json!(clipboard.status())),
        Command::CopyProcessingSettings(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let status = clipboard.copy(controller, &args.targets)?;
            Ok(json!({"clipboard_status":status}))
        }
        Command::PasteProcessingSettings(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let label = controller.set_edit_label("Paste processing settings".into());
            let paste = clipboard.paste(
                controller,
                &args.targets,
                args.expected_clipboard_generation,
            );
            controller.set_edit_label(label);
            let paste = paste?;
            Ok(
                json!({"status":paste.status,"changed":paste.changed,"applied_ids":paste.applied_ids,"skipped":paste.skipped,"clipboard_status":clipboard.status(),"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        command => run_command(controller, command, persistence),
    }
}

/// Parse and run one action on a standalone controller without the
/// application processing clipboard.
pub fn run_action(
    controller: &mut Controller,
    action: &str,
    arguments: Value,
) -> ActionResult<Value> {
    run_command(
        controller,
        Command::parse(action, arguments)?,
        &file_io::FilesystemProjectPersistence,
    )
}

/// Runs one command with its history entries named after it.
fn run_command(
    controller: &mut Controller,
    command: Command,
    persistence: &dyn file_io::ProjectPersistence,
) -> ActionResult<Value> {
    let outer = controller.set_edit_label(command.history_label());
    let result = run_labelled_command(controller, command, persistence);
    controller.set_edit_label(outer);
    result
}

fn run_labelled_command(
    controller: &mut Controller,
    command: Command,
    persistence: &dyn file_io::ProjectPersistence,
) -> ActionResult<Value> {
    let cut = matches!(command, Command::PrepareCutFragment(_));
    if matches!(
        command,
        Command::PreviewProcessingDocument(_)
            | Command::PreviewScoreDocument(_)
            | Command::PreviewScoreRectangle(_)
    ) && controller
        .document()
        .shapes
        .iter()
        .any(|shape| matches!(shape, crate::model::Shape::Bitmap { .. }))
    {
        return Err(ActionError::new(
            "raster_processing_not_implemented",
            "This vector diagnostic does not support bitmap artwork; use Process or prepare_job",
        ));
    }
    match command {
        Command::CopyProcessingSettings(_)
        | Command::PasteProcessingSettings(_)
        | Command::ProcessingClipboardStatus(_) => Err(ActionError::new(
            "application_service_required",
            "Processing clipboard actions require application-owned service dispatch",
        )),
        command if command.is_sheet() => sheets::run(controller, command),

        Command::ImportMaterialCatalogue(args) => {
            if [&args.source_path, &args.cache_path]
                .into_iter()
                .any(|path| path.is_empty() || path.len() > 4096)
            {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Catalogue paths must contain 1–4096 UTF-8 bytes",
                ));
            }
            controller
                .import_material_catalogue(
                    Path::new(&args.source_path),
                    Path::new(&args.cache_path),
                )
                .map_err(|error| ActionError::new("catalogue_import_error", error.to_string()))?;
            let (catalogue, digest) = controller.material_catalogue().expect("imported catalogue");
            Ok(catalogue_status(catalogue, digest))
        }
        Command::LoadMaterialCatalogue(args) => {
            if args.path.is_empty() || args.path.len() > 4096 {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Catalogue cache path must contain 1–4096 UTF-8 bytes",
                ));
            }
            controller
                .load_material_catalogue(Path::new(&args.path))
                .map_err(|error| ActionError::new("catalogue_load_error", error.to_string()))?;
            let (catalogue, digest) = controller.material_catalogue().expect("loaded catalogue");
            Ok(catalogue_status(catalogue, digest))
        }
        Command::MaterialCatalogueStatus(_) => Ok(controller.material_catalogue().map_or_else(
            || json!({"loaded":false}),
            |(catalogue, digest)| catalogue_status(catalogue, digest),
        )),
        Command::MaterialSummary(args) => {
            if args.material_id < 0
                || args.expected_snapshot_sha256.len() != 64
                || !args
                    .expected_snapshot_sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Invalid material summary request",
                ));
            }
            let (catalogue, digest) = controller.material_catalogue().ok_or_else(|| {
                ActionError::new(
                    "catalogue_not_loaded",
                    "Load a local material catalogue cache first",
                )
            })?;
            if digest != args.expected_snapshot_sha256 {
                return Err(ActionError::new(
                    "stale_catalogue",
                    "Loaded catalogue snapshot has changed",
                ));
            }
            let record = catalogue.material(args.material_id).ok_or_else(|| {
                ActionError::new(
                    "material_not_found",
                    "Material ID is not present in the loaded catalogue",
                )
            })?;
            Ok(json!({"snapshot_sha256":digest,"material":material_summary(record)}))
        }
        Command::SearchMaterials(args) => {
            if args.offset > 10_000
                || args.limit == 0
                || args.limit > 50
                || args.query.len() > 200
                || [
                    &args.category_code,
                    &args.subcategory_code,
                    &args.device_code,
                    &args.head_code,
                    &args.laser_source_code,
                    &args.laser_power_code,
                    &args.processing_mode,
                    &args.processing_type,
                ]
                .into_iter()
                .flatten()
                .any(|s| s.is_empty() || s.len() > 128)
            {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Invalid bounded material search request",
                ));
            }
            let (catalogue, digest) = controller.material_catalogue().ok_or_else(|| {
                ActionError::new(
                    "catalogue_not_loaded",
                    "Load a local material catalogue cache first",
                )
            })?;
            let filter = |variant: &RecipeVariant| {
                let key = &variant.key;
                args.device_code
                    .as_ref()
                    .is_none_or(|v| v == &key.device_code)
                    && args.head_code.as_ref().is_none_or(|v| v == &key.head_code)
                    && args
                        .laser_source_code
                        .as_ref()
                        .is_none_or(|v| key.laser_source_code.as_ref() == Some(v))
                    && args
                        .laser_power_code
                        .as_ref()
                        .is_none_or(|v| v == &key.laser_power_code)
                    && args
                        .processing_mode
                        .as_ref()
                        .is_none_or(|v| v == &key.processing_mode)
                    && args
                        .processing_type
                        .as_ref()
                        .is_none_or(|v| v == &key.processing_type)
            };
            let has_filter = args.device_code.is_some()
                || args.head_code.is_some()
                || args.laser_source_code.is_some()
                || args.laser_power_code.is_some()
                || args.processing_mode.is_some()
                || args.processing_type.is_some();
            let order = if args.recent {
                controller
                    .recent_material_order()
                    .map_err(|error| ActionError::new("catalogue_error", error.to_string()))?
            } else {
                Vec::new()
            };
            let (total, records) = catalogue
                .search_filtered_ordered(&args.query, args.offset, args.limit, &order, |record| {
                    if args.category_code.as_deref().is_some_and(|code| {
                        material_category_code(record, "categoryCode") != Some(code)
                    }) || args.subcategory_code.as_deref().is_some_and(|code| {
                        material_category_code(record, "secondCategoryCode") != Some(code)
                    }) {
                        return Ok(false);
                    }
                    if !has_filter {
                        return Ok(true);
                    }
                    Ok(catalogue.variants(record.id)?.iter().any(&filter))
                })
                .map_err(|error| ActionError::new("catalogue_error", error.to_string()))?;
            let page: Vec<Value> = records.into_iter().map(material_summary).collect();
            Ok(
                json!({"snapshot_sha256":digest,"total":total,"offset":args.offset,"limit":args.limit,"materials":page,"categories":material_categories(catalogue)}),
            )
        }
        Command::MaterialRecipes(args) => {
            if args.material_id < 0 || args.offset > 100_000 || args.limit == 0 || args.limit > 20 {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Invalid bounded recipe page request",
                ));
            }
            let (catalogue, digest) = controller.material_catalogue().ok_or_else(|| {
                ActionError::new(
                    "catalogue_not_loaded",
                    "Load a local material catalogue cache first",
                )
            })?;
            let mut variants = catalogue
                .variants(args.material_id)
                .map_err(|error| ActionError::new("material_not_found", error.to_string()))?;
            // An unreadable saved library only hides the stars; the catalogue
            // is independent of it.
            let library = controller.recipe_library();
            let starred = |variant: &RecipeVariant| {
                library.as_ref().is_ok_and(|library| {
                    library.is_favourite(&RecipeRef::Catalogue {
                        material_id: args.material_id,
                        variant_id: variant.id,
                    })
                })
            };
            variants.sort_by_key(|variant| !starred(variant));
            let total = variants.len();
            let recipes: Vec<Value> = variants
                .into_iter()
                .skip(args.offset)
                .take(args.limit)
                .map(|variant| {
                    let favourite = starred(&variant);
                    let mut row = recipe_summary(variant)?;
                    row["favourite"] = json!(favourite);
                    Ok(row)
                })
                .collect::<ActionResult<_>>()?;
            Ok(
                json!({"snapshot_sha256":digest,"material_id":args.material_id,"total":total,"offset":args.offset,"limit":args.limit,"recipes":recipes,
                    "favourites_error":library.as_ref().err().map(ToString::to_string)}),
            )
        }
        Command::CanvasMaterialState(args) => {
            let _ = args.scope;
            Ok(controller.canvas_material_state())
        }
        Command::PreviewCanvasMaterial(args) => Ok(controller.preview_canvas_material(&args)?),
        Command::ApplyCanvasMaterial(args) => Ok(controller.apply_canvas_material(&args)?),
        Command::SetTargetsVectorOperation(args) => Ok(
            json!({"changed":controller.set_targets_vector_operation(&args.targets, args.operation, args.expected_selection_epoch)?,"state":controller.canvas_material_state()}),
        ),
        Command::SetVectorOperation(args) => Ok(
            json!({"changed":controller.set_vector_operation(args.shape_id,args.operation,args.expected_selection_epoch)?,"state":controller.canvas_material_state()}),
        ),
        Command::SetObjectState(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let changed = controller.set_object_state(&args.targets, args.hidden, args.locked)?;
            Ok(
                json!({"changed":changed,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::PatchTargetsFillSettings(args) => Ok(
            json!({"changed":controller.patch_targets_fill_settings(&args.targets, args.patch, args.expected_selection_epoch)?,"state":controller.canvas_material_state()}),
        ),
        Command::PatchTargetsFoilSettings(args) => Ok(
            json!({"changed":controller.patch_targets_foil_settings(&args.targets, args.patch, args.expected_selection_epoch)?,"state":controller.canvas_material_state()}),
        ),
        Command::SetFillSettings(args) => Ok(
            json!({"changed":controller.set_fill_settings(args.shape_id,args.settings,args.expected_selection_epoch)?,"state":controller.canvas_material_state()}),
        ),
        Command::ApplyMaterialRecipe(args) => {
            if args.targets.is_empty()
                || args.targets.len() > crate::model::MAX_SHAPES + crate::model::MAX_GROUPS
                || args.expected_catalogue_sha256.len() != 64
                || !args
                    .expected_catalogue_sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || args.variant_id < 0
            {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Invalid material recipe selection or snapshot digest",
                ));
            }
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            Ok(json!(controller.apply_material_recipe(
                &args.targets,
                &args.expected_catalogue_sha256,
                &args.recipe_key,
                args.variant_id
            )?))
        }
        Command::UserRecipes(args) => user_recipes(controller, args.favourites_only),
        Command::SaveUserRecipe(args) => {
            let process = match (args.targets, args.settings) {
                (Some(targets), None) => {
                    composition_guard(controller, &targets, args.expected_selection_epoch)?;
                    controller.capture_recipe_settings(&targets)?
                }
                (None, Some(settings)) => settings,
                _ => {
                    return Err(ActionError::new(
                        "invalid_arguments",
                        "Give either targets or settings to save",
                    ));
                }
            };
            let (id, library) =
                controller.edit_recipe_library(|library| library.add(args.details, process))?;
            Ok(json!({"recipe": user_recipe(&library, id)?}))
        }
        Command::UpdateUserRecipe(args) => {
            let (_, library) = controller.edit_recipe_library(|library| {
                library.update(args.id, args.details, args.settings)
            })?;
            Ok(json!({"recipe": user_recipe(&library, args.id)?}))
        }
        Command::DuplicateUserRecipe(args) => {
            let (id, library) =
                controller.edit_recipe_library(|library| library.duplicate(args.id))?;
            Ok(json!({"recipe": user_recipe(&library, id)?}))
        }
        Command::DeleteUserRecipe(args) => {
            controller.edit_recipe_library(|library| library.delete(args.id))?;
            Ok(json!({"deleted": args.id}))
        }
        Command::SetRecipeFavourite(args) => {
            let (changed, _) = controller.edit_recipe_library(|library| {
                library.set_favourite(args.recipe.clone(), args.favourite)
            })?;
            Ok(json!({"changed": changed, "recipe": args.recipe, "favourite": args.favourite}))
        }
        Command::ApplyUserRecipe(args) => {
            if let Some(targets) = &args.targets {
                composition_guard(controller, targets, args.expected_selection_epoch)?;
            } else if args.expected_selection_epoch.is_some() {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "A selection guard needs targets",
                ));
            }
            Ok(json!(
                controller.apply_user_recipe(args.id, args.targets.as_deref())?
            ))
        }
        Command::RenameProject(args) => {
            let changed = controller.rename_project(&args.name)?;
            Ok(json!({"changed": changed, "name": controller.document().name}))
        }
        Command::Document(_) => Ok(
            json!({"document": controller.document(), "active_sheet_id":controller.active_sheet_id(), "export_scope":"active_sheet", "requires_project_file": controller.sheets().len() > 1 || controller.document().shapes.iter().any(|shape| matches!(shape, crate::model::Shape::Bitmap { .. }))}),
        ),
        Command::Json(_) => {
            let bytes = controller.document().to_json()?;
            let text = String::from_utf8(bytes)
                .map_err(|e| ActionError::new("internal_error", e.to_string()))?;
            Ok(json!({"json": text}))
        }
        Command::Svg(_) => {
            require_finished_vector(controller)?;
            Ok(json!({"svg": controller.document().svg()?}))
        }
        Command::LoadJson(args) => {
            let bytes = serde_json::to_vec(&args.document)
                .map_err(|e| ActionError::new("invalid_arguments", e.to_string()))?;
            controller.load_json(&bytes)?;
            Ok(json!({"document": controller.document()}))
        }
        Command::OpenFile(a) if is_xs(&a.path) => {
            let warnings = open_xs_project(controller, &a.path)?;
            Ok(json!({"document": controller.document(), "warnings": warnings}))
        }
        Command::OpenFile(a) => {
            let bytes = file_io::read_project(&a.path)?;
            project(controller.load_project_bytes(&bytes))?;
            Ok(json!({"document": controller.document()}))
        }
        Command::ImportBitmapFile(args) => {
            bitmap_path(&args.path)?;
            require_finished_vector(controller)?;
            let bytes = file_io::read_bitmap(&args.path)?;
            Ok(json!(controller.import_bitmap(
                &bytes,
                crate::raster::BitmapImportOptions {
                    width_mm: args.width_mm
                }
            )?))
        }
        Command::CommonEngraveSettings(args) => {
            Ok(json!({"engrave_settings": controller.common_engrave_settings(&args.targets)?}))
        }
        Command::SetEngraveSettings(args) => {
            require_finished_vector(controller)?;
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let changed = controller.set_engrave_settings(&args.targets, args.settings)?;
            Ok(json!({"changed": changed, "document": controller.document()}))
        }
        Command::ImportSvg(args) => {
            Ok(json!({"id": controller.import_svg_rectangle(args.svg.as_bytes())?}))
        }
        Command::ImportSvgFile(args) => {
            let bytes = file_io::read_document(&args.path)?;
            Ok(json!({"id": controller.import_svg_rectangle(&bytes)?}))
        }
        Command::ImportSvgDesign(args) => Ok(json!(controller.import_svg_design_with_profile(
            args.svg.as_bytes(),
            args.unit_profile.unwrap_or_default()
        )?)),
        Command::ImportDesignFile(args) => {
            let bytes = file_io::read_vector(&args.path)?;
            Ok(json!(controller.import_vector_design(
                &bytes,
                args.unit_profile.unwrap_or_default()
            )?))
        }
        Command::SelectTargets(args) => {
            if args
                .expected_selection_epoch
                .is_some_and(|epoch| epoch != controller.vector_state().selection_epoch)
            {
                return Err(ActionError::new(
                    "selection_changed",
                    "Selection changed; inspect the current selection before retrying",
                ));
            }
            Ok(json!({"vector_state":controller.select_targets(args.targets,args.change)?}))
        }
        Command::TargetsBounds(args) => Ok(json!(controller.targets_bounds(&args.targets)?)),
        Command::SnapPosition(args) => snap_position(controller.document(), args),
        Command::TargetsOutputState(args) => Ok(json!(
            controller.targets_output_state(args.scope, &args.targets)?
        )),
        Command::SetTargetsOutput(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let changed = controller.set_targets_output(args.scope, &args.targets, args.enabled)?;
            Ok(
                json!({"changed":changed,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::TargetsProcessingSettings(args) => Ok(
            json!({"processing_settings":controller.targets_processing_settings(&args.targets)?}),
        ),
        Command::MarqueeTargets(args) => Ok(
            json!({"targets":crate::controller::marquee_targets(controller.document(),args.area,args.deep)?}),
        ),
        Command::ClipboardGuard(_) => Ok(json!(controller.clipboard_guard()?)),
        Command::CopyFragment(args) | Command::PrepareCutFragment(args) => {
            bitmap_path(&args.path)?;
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let (fragment, receipt) = if cut {
                let (f, r) = controller.prepare_cut_fragment(&args.targets)?;
                (f, Some(r))
            } else {
                (controller.copy_fragment(&args.targets)?, None)
            };
            let bytes = fragment.encode()?;
            if let Err(error) = write_clipboard_file(&args.path, &bytes, args.replace) {
                if let Some(r) = &receipt {
                    let _ = controller.cancel_cut_fragment(&r.ticket);
                }
                return Err(error);
            }
            Ok(
                json!({"path":args.path,"bytes":bytes.len(),"digest":crate::raster::sha256(&bytes),"content_id":fragment.content_id(),"cut":receipt,"transport":"file","publication":"file_written; explicit commit acknowledges receipt, not OS clipboard ownership"}),
            )
        }
        Command::CommitCutFragment(args) => {
            let changed = controller.commit_cut_fragment(&args.ticket, &args.digest)?;
            Ok(json!({"changed":changed,"vector_state":controller.vector_state()}))
        }
        Command::CancelCutFragment(args) => {
            controller.cancel_cut_fragment(&args.ticket)?;
            Ok(json!({"cancelled":true}))
        }
        Command::PasteFragment(args) => {
            bitmap_path(&args.path)?;
            let bytes = file_io::read_project(&args.path)?;
            let fragment = controller.decode_clipboard_fragment(&bytes)?;
            paste_decoded_clipboard(controller, args, &fragment)
        }
        Command::DuplicateTargets(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let result = controller.duplicate_targets(&args.targets)?;
            let mut result = json!(result);
            result["vector_state"] = json!(controller.vector_state());
            Ok(result)
        }
        Command::GroupTargets(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let result = controller.group_targets(&args.targets)?;
            Ok(json!(result))
        }
        Command::UngroupTargets(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let result = controller.ungroup_targets(&args.targets)?;
            Ok(json!(result))
        }
        Command::DeleteTargets(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let result = controller.delete_targets(&args.targets)?;
            Ok(
                json!({"changed":result,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::SelectSame(args) => {
            if args
                .expected_selection_epoch
                .is_some_and(|epoch| epoch != controller.vector_state().selection_epoch)
            {
                return Err(ActionError::new(
                    "selection_changed",
                    "Selection changed; inspect the current selection before retrying",
                ));
            }
            Ok(json!({"vector_state":controller.select_same(&args.targets, args.property)?}))
        }
        Command::DeleteDuplicates(_) => Ok(
            json!({"removed":controller.delete_duplicates()?,"document":controller.document(),"vector_state":controller.vector_state()}),
        ),
        Command::RenameObject(args) => {
            composition_guard(controller, &[args.target], args.expected_selection_epoch)?;
            let changed = controller.rename_object(args.target, &args.name)?;
            Ok(
                json!({"changed":changed,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::MoveObjects(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let changed =
                controller.move_objects(&args.targets, args.parent_group_id, args.before)?;
            Ok(
                json!({"changed":changed,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::FlipTargets(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let changed = controller.flip_targets(&args.targets, args.axis)?;
            Ok(
                json!({"changed":changed,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::CombineTargets(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let ids = controller.combine_targets(&args.targets, args.operation)?;
            Ok(
                json!({"ids":ids,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::MakeCompound(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let id = controller.make_compound(&args.targets)?;
            Ok(
                json!({"id":id,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::ReleaseCompound(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let ids = controller.release_compound(&args.targets)?;
            Ok(
                json!({"ids":ids,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::MakeClippingMask(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let id = controller.make_clip_mask(args.mask, &args.targets)?;
            Ok(json!({"id":id,"vector_state":controller.vector_state()}))
        }
        Command::ReleaseClippingMask(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let ids = controller.release_clip_mask(&args.targets)?;
            Ok(json!({"ids":ids,"vector_state":controller.vector_state()}))
        }
        Command::TrimAt(args) => {
            let point = crate::model::Point {
                x: args.x,
                y: args.y,
            };
            let id = controller.trim_at(args.target, point, args.tolerance_mm)?;
            Ok(
                json!({"id":id,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::OffsetTargets(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let ids = controller.offset_targets(&args.targets, args.settings)?;
            Ok(
                json!({"ids":ids,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::RotateTargets(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let changed = controller.rotate_targets(&args.targets, args.degrees)?;
            Ok(
                json!({"changed":changed,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::TranslateTargets(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let result = controller.translate_targets(&args.targets, args.delta_x, args.delta_y)?;
            Ok(
                json!({"changed":result,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::ReorderTargets(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let changed = controller.reorder_targets(&args.targets, args.operation)?;
            Ok(
                json!({"changed":changed,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::SetCornerRadius(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let changed = controller.set_corner_radius(&args.targets, args.radius, args.style)?;
            Ok(
                json!({"changed":changed,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::AlignTargets(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let changed = controller.align_targets(&args.targets, args.relative_to, args.mode)?;
            Ok(
                json!({"changed":changed,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::FitTargetsToBed(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let changed = controller.fit_targets_to_bed(&args.targets)?;
            Ok(
                json!({"changed":changed,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::DistributeTargets(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let changed = controller.distribute_targets(&args.targets, args.axis, args.spacing)?;
            Ok(
                json!({"changed":changed,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::NestTargets(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let result = controller.nest_targets(&args.targets, args.options())?;
            let mut result = json!(result);
            result["document"] = json!(controller.document());
            result["vector_state"] = json!(controller.vector_state());
            Ok(result)
        }
        Command::ArrayTargets(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let result = controller.array_targets(&args.targets, &args.layout)?;
            let mut result = json!(result);
            result["vector_state"] = json!(controller.vector_state());
            Ok(result)
        }
        Command::SetTargetsPosition(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let result = controller.set_targets_position(&args.targets, args.axis, args.value)?;
            Ok(
                json!({"changed":result,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::SetTargetsBounds(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let changed = controller.set_targets_bounds(
                &args.targets,
                crate::composition::TargetBounds {
                    x: args.x,
                    y: args.y,
                    width: args.width,
                    height: args.height,
                },
            )?;
            Ok(
                json!({"changed":changed,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::ResizeTargets(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let result = controller.resize_targets(
                &args.targets,
                crate::handles::Resize {
                    width: args.width,
                    height: args.height,
                    lock_aspect: args.lock_aspect,
                    anchor: args.anchor,
                },
            )?;
            Ok(
                json!({"changed":result,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::SetTargetsProcessingMode(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let result = controller.set_targets_processing_mode(&args.targets, args.mode)?;
            Ok(
                json!({"changed":result,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::SetPlanningKeys(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let changed =
                controller.set_planning_keys(&args.targets, args.layer_id, args.priority_id)?;
            Ok(
                json!({"changed":changed,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::ListLayers(_) => Ok(json!({"layers":controller.cut_list()})),
        Command::SetTargetsLayer(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let changed = controller.set_targets_layer(&args.targets, args.layer)?;
            Ok(
                json!({"changed":changed,"layers":controller.cut_list(),"document":controller.document()}),
            )
        }
        Command::SetLayer(args) => {
            let changed = controller.set_layer(&args)?;
            Ok(
                json!({"changed":changed,"layers":controller.cut_list(),"document":controller.document()}),
            )
        }
        Command::ImportBedPhoto(args) => {
            bitmap_path(&args.path)?;
            let bytes = file_io::read_photo(&args.path)?;
            let found = controller.import_bed_photo(&bytes)?;
            let mut reply = bed_photo_reply(controller, true);
            reply["found_markers"] = json!(found);
            Ok(reply)
        }
        Command::AddBedMarkers(_) => Ok(json!(controller.add_bed_markers()?)),
        Command::SetBedPhoto(args) => {
            let changed = controller.set_bed_photo(&args)?;
            Ok(bed_photo_reply(controller, changed))
        }
        Command::ClearBedPhoto(_) => {
            let changed = controller.clear_bed_photo()?;
            Ok(bed_photo_reply(controller, changed))
        }
        Command::MoveLayer(args) => {
            let changed = controller.move_layer(args.layer, args.position)?;
            Ok(
                json!({"changed":changed,"layers":controller.cut_list(),"document":controller.document()}),
            )
        }
        Command::SetProcessingOrdering(args) => {
            let changed = controller.set_processing_ordering(args.ordering)?;
            Ok(
                json!({"changed":changed,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::PatchTargetsProcessSettings(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let result =
                controller.patch_targets_process_settings(&args.targets, args.mode, args.patch)?;
            Ok(
                json!({"changed":result,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::SetTargetsProcessSettings(args) => {
            composition_guard(controller, &args.targets, args.expected_selection_epoch)?;
            let result =
                controller.set_targets_process_settings(&args.targets, args.mode, args.settings)?;
            Ok(
                json!({"changed":result,"document":controller.document(),"vector_state":controller.vector_state()}),
            )
        }
        Command::SelectTarget(args) => {
            Ok(json!({"vector_state":controller.select_target(args.target)?}))
        }
        Command::Measure(args) => measure(controller, args),
        Command::TargetBounds(args) => {
            let bounds = controller.target_bounds(args.target)?;
            Ok(json!(bounds))
        }
        Command::SetTargetPosition(args) => {
            let changed = controller.set_target_position(args.target, args.axis, args.value)?;
            Ok(json!({"changed":changed,"document":controller.document()}))
        }
        Command::ResizeTarget(args) => {
            let changed =
                controller.resize_target(args.target, args.axis, args.value, args.lock_aspect)?;
            Ok(json!({"changed":changed,"document":controller.document()}))
        }
        Command::TranslateTarget(args) => {
            if let Some(expected_epoch) = args.expected_selection_epoch {
                let selection = controller.vector_state();
                if selection.selection != Some(args.target)
                    || selection.selection_epoch != expected_epoch
                {
                    return Err(ActionError::new(
                        "selection_changed",
                        "Selection changed during the gesture; inspect the current selection before retrying",
                    ));
                }
            }
            let changed = controller.translate_target(args.target, args.delta_x, args.delta_y)?;
            Ok(json!({"changed":changed,"document":controller.document()}))
        }
        Command::GroupBounds(args) => {
            let (x, y, width, height) = controller.group_bounds(args.group_id)?;
            Ok(json!({"x":x,"y":y,"width":width,"height":height}))
        }
        Command::GroupProcessingSettings(args) => {
            Ok(json!({"processing_settings":controller.group_processing_settings(args.group_id)?}))
        }
        Command::SetGroupProcessingMode(args) => {
            let changed = controller.set_group_processing_mode(args.group_id, args.mode)?;
            Ok(json!({"changed":changed,"document":controller.document()}))
        }
        Command::SetGroupProcessSettings(args) => {
            let changed =
                controller.set_group_process_settings(args.group_id, args.mode, args.settings)?;
            Ok(json!({"changed":changed,"document":controller.document()}))
        }
        Command::Ungroup(args) => Ok(json!({"shape_ids":controller.ungroup(args.group_id)?})),
        Command::BeginPreparedPreview(args) => begin_prepared_preview(controller, args, None),
        Command::GetPreparedPreview(_) => {
            Ok(json!({"prepared_preview":controller.get_prepared_preview()}))
        }
        Command::ControlPreparedPreview(args) => {
            let snapshot = controller
                .control_prepared_preview(
                    &args.expected_generation,
                    args.expected_control_revision,
                    args.command,
                )
                .map_err(playback_error)?;
            Ok(json!({"prepared_preview":snapshot}))
        }
        Command::PrepareJob(args) => {
            let job = prepare_action_job(controller, args.context)?;
            Ok(json!({"summary": job_summary(&job)?}))
        }
        Command::PrepareFramePlan(args) => {
            if args.selected_ids.len() > crate::model::MAX_SHAPES {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Frame selection exceeds the document shape limit",
                ));
            }
            if controller.has_active_vector() {
                return Err(ActionError::new(
                    "unfinished_vector",
                    "Finish or discard the active Vector before preparing a frame plan",
                ));
            }
            let plan = controller.prepare_frame_plan(crate::framing::FramePlanInput {
                document_id: &args.document_id,
                revision: args.revision,
                selected_ids: &args.selected_ids,
                speed_mm_s: args.speed_mm_s,
                return_xy_mm: args.return_xy_mm,
                position_observation_sha256: &args.position_observation_sha256,
                position_observed_at_ms: args.position_observed_at_ms,
                connection_epoch: args.connection_epoch,
            })?;
            Ok(json!({
                "frame_plan": plan,
                "provenance_verified": false,
                "qualification": "offline_only"
            }))
        }
        Command::PrepareFrameJob(args) => {
            if args.selected_ids.len() > crate::model::MAX_SHAPES {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Frame selection exceeds the document shape limit",
                ));
            }
            if controller.has_active_vector() {
                return Err(ActionError::new(
                    "unfinished_vector",
                    "Finish or discard the active Vector before preparing a frame job",
                ));
            }
            let job = controller.prepare_frame_job(crate::framing::FramePlanInput {
                document_id: &args.document_id,
                revision: args.revision,
                selected_ids: &args.selected_ids,
                speed_mm_s: args.speed_mm_s,
                return_xy_mm: args.return_xy_mm,
                position_observation_sha256: &args.position_observation_sha256,
                position_observed_at_ms: args.position_observed_at_ms,
                connection_epoch: args.connection_epoch,
            })?;
            let gcode_utf8 = std::str::from_utf8(job.gcode_bytes())
                .map_err(|_| ActionError::new("internal_error", "Frame output is not UTF-8"))?;
            Ok(json!({
                "frame_job": {
                    "gcode_utf8": gcode_utf8,
                    "gcode_sha256": job.gcode_sha256(),
                    "plan_sha256": job.plan_sha256(),
                    "power": job.power(),
                    "cycle_count": job.cycle_count(),
                    "max_coordinate_error_mm": job.max_coordinate_error_mm()
                },
                "provenance_verified": false,
                "qualification": "offline_only"
            }))
        }
        Command::ExportJobFile(args) => {
            if args.path.is_empty() || args.path.len() > MAX_JOB_EXPORT_PATH_BYTES {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Job export path must have 1 to 4096 UTF-8 bytes",
                ));
            }
            let job = prepare_action_job(controller, args.context)?;
            let summary = job_summary(&job)?;
            let crate::job::PreparedPlanarJob {
                gcode, processing, ..
            } = job;
            drop(processing);
            let bytes = match args.format {
                ExportJobFormat::Gcode => gcode.into_bytes(),
                ExportJobFormat::TaskArchive => {
                    let archive = crate::job_archive::build_single_task_archive(gcode.as_bytes())
                        .map_err(|error| {
                        ActionError::new("validation_error", error.to_string())
                    })?;
                    drop(gcode);
                    archive.zip_bytes
                }
            };
            let digest = format!("{:x}", Sha256::digest(&bytes));
            file_io::write_atomic(&args.path, &bytes)?;
            Ok(
                json!({"summary":summary,"file":{"path":args.path,"format":args.format,"bytes":bytes.len(),"sha256":digest}}),
            )
        }
        Command::SaveFile(a) => {
            require_finished_vector(controller)?;
            let bytes = project(controller.project_bytes())?;
            file_io::write_atomic_with_project_persistence(
                persistence,
                std::path::Path::new(&a.path),
                &bytes,
            )?;
            Ok(json!({"path": a.path, "bytes": bytes.len()}))
        }
        Command::ExportSvgFile(a) => {
            require_finished_vector(controller)?;
            let document = controller.document();
            let svg = if a.selection_only {
                let ids = crate::controller::resolve_target_leaf_ids(
                    document,
                    controller.selection_targets(),
                )?;
                if ids.is_empty() {
                    return Err(ActionError::new(
                        "invalid_arguments",
                        "Select objects to export",
                    ));
                }
                document.svg_of(|id| ids.contains(&id))?
            } else {
                document.svg()?
            };
            file_io::write_atomic(&a.path, svg.as_bytes())?;
            Ok(json!({"path": a.path, "bytes": svg.len()}))
        }
        Command::NewDocument(_) | Command::Clear(_) => {
            controller.clear();
            Ok(json!({"document": controller.document()}))
        }
        Command::AddRectangle(a) => {
            Ok(json!({"id": controller.add_rectangle(a.x, a.y, a.width, a.height)?}))
        }
        Command::CreateRectangle(a) => Ok(
            json!({"id": controller.create_rectangle(a.x, a.y, a.width, a.height, a.corners, a.expected_selection_epoch)?}),
        ),
        Command::CreateMaterialTestGrid(a) => Ok(
            json!({"ids": controller.create_material_test_grid(&a.grid, a.position, a.expected_selection_epoch)?, "vector_state": controller.vector_state()}),
        ),
        Command::CreateLine(a) => Ok(
            json!({"id": controller.create_line(a.start, a.end_point, a.expected_selection_epoch)?}),
        ),
        Command::CreatePolygon(a) => Ok(
            json!({"id": controller.create_polygon(a.x, a.y, a.width, a.height, a.expected_selection_epoch)?}),
        ),
        Command::CreateStar(a) => Ok(
            json!({"id": controller.create_star(a.x, a.y, a.width, a.height, a.expected_selection_epoch)?}),
        ),
        Command::SetPolygonCount(a) => Ok(
            json!({"changed": controller.set_polygon_count(a.id, a.count, a.expected_selection_epoch)?}),
        ),
        Command::SetStarCount(a) => Ok(
            json!({"changed": controller.set_star_count(a.id, a.count, a.expected_selection_epoch)?}),
        ),
        Command::SetStarInnerScale(a) => Ok(
            json!({"changed": controller.set_star_inner_scale(a.id, a.inner_scale, a.expected_selection_epoch)?}),
        ),
        Command::AddEllipse(a) => {
            if a.expected_selection_epoch
                .is_some_and(|epoch| epoch != controller.vector_state().selection_epoch)
            {
                return Err(ActionError::new(
                    "selection_changed",
                    "Selection changed during Ellipse creation",
                ));
            }
            Ok(json!({"id": controller.add_ellipse(a.x, a.y, a.width, a.height)?}))
        }
        Command::JobTimeHistory(_) => {
            use crate::application_storage::{MAX_JOB_TIMES, application_path, job_time_history};
            let runs = match application_path().filter(|path| path.exists()) {
                Some(path) => job_time_history(&path)
                    .map_err(|error| ActionError::new("storage_error", error.to_string()))?,
                None => Vec::new(),
            };
            Ok(json!({"runs": runs, "max_runs": MAX_JOB_TIMES}))
        }
        Command::ListFonts(_) => Ok(
            json!({"fonts": controller.list_fonts(), "inventory": controller.font_inventory_diagnostics(), "missing": controller.missing_fonts()}),
        ),
        Command::AddText(a) => {
            if a.expected_selection_epoch
                .is_some_and(|epoch| epoch != controller.vector_state().selection_epoch)
            {
                return Err(ActionError::new(
                    "selection_changed",
                    "Selection changed during text creation",
                ));
            }
            let id = controller.add_text(a.spec, a.placement)?;
            Ok(json!({"id": id}))
        }
        Command::SetText(a) => {
            composition_guard(
                controller,
                &[crate::composition::SelectionTarget::Shape { id: a.id }],
                a.expected_selection_epoch,
            )?;
            let changed = controller.set_text(a.id, a.spec)?;
            Ok(json!({"changed": changed}))
        }
        Command::AddCode(a) => {
            selection_unchanged(controller, a.expected_selection_epoch)?;
            Ok(json!({"id": controller.add_code(a.spec, a.center, a.width_mm)?}))
        }
        Command::Generate(a) => {
            selection_unchanged(controller, a.expected_selection_epoch)?;
            let (ids, sheets) = controller.generate(&a.generator, a.center, a.area_mm)?;
            Ok(json!({"ids": ids, "sheets": sheets}))
        }
        Command::SetCode(a) => {
            composition_guard(
                controller,
                &[crate::composition::SelectionTarget::Shape { id: a.id }],
                a.expected_selection_epoch,
            )?;
            Ok(json!({"changed": controller.set_code(a.id, a.spec)?}))
        }
        Command::ConvertTextToPath(a) => {
            text_guard(controller, &a)?;
            controller.convert_text_to_path(a.id)?;
            Ok(json!({"id": a.id, "vector_state": controller.vector_state()}))
        }
        Command::TraceBitmap(a) => {
            composition_guard(
                controller,
                &[crate::composition::SelectionTarget::Shape { id: a.id }],
                a.expected_selection_epoch,
            )?;
            let id = controller.trace_bitmap(a.id, a.options, a.traced)?;
            Ok(json!({"id": id, "vector_state": controller.vector_state()}))
        }
        Command::CropBitmap(a) => {
            composition_guard(
                controller,
                &[crate::composition::SelectionTarget::Shape { id: a.id }],
                a.expected_selection_epoch,
            )?;
            let changed = controller.crop_bitmap(a.id, a.rect, a.ratio)?;
            Ok(json!({"changed": changed, "vector_state": controller.vector_state()}))
        }
        Command::SplitText(a) => {
            text_guard(controller, &a)?;
            let ids = controller.split_text(a.id)?;
            Ok(json!({"ids": ids, "vector_state": controller.vector_state()}))
        }
        Command::ImportTextCsv(a) => {
            composition_guard(
                controller,
                &[crate::composition::SelectionTarget::Shape { id: a.id }],
                a.expected_selection_epoch,
            )?;
            let bytes = file_io::read_document(&a.path)?;
            let csv = String::from_utf8(bytes)
                .map_err(|_| ActionError::new("text_variable", "The CSV file isn't UTF-8 text"))?;
            Ok(json!({"changed": controller.import_text_csv(a.id, &csv)?}))
        }
        Command::AdvanceTextVariables(a) => {
            let ids =
                controller.advance_text_variables(a.by, a.to, crate::controller::local_now())?;
            Ok(json!({"ids": ids}))
        }
        Command::AttachTextToPath(a) => {
            composition_guard(
                controller,
                &[
                    crate::composition::SelectionTarget::Shape { id: a.id },
                    crate::composition::SelectionTarget::Shape { id: a.path_id },
                ],
                a.expected_selection_epoch,
            )?;
            controller.attach_text_to_path(a.id, a.path_id)?;
            Ok(json!({"id": a.id, "vector_state": controller.vector_state()}))
        }
        Command::DetachTextFromPath(a) => {
            text_guard(controller, &a)?;
            let path_id = controller.detach_text_from_path(a.id)?;
            Ok(json!({"id": a.id, "path_id": path_id, "vector_state": controller.vector_state()}))
        }
        Command::AddPath(a) => Ok(json!({"id": controller.add_path(a.points)?})),
        Command::EditPath(a) => {
            composition_guard(
                controller,
                &[crate::composition::SelectionTarget::Shape { id: a.id }],
                a.expected_selection_epoch,
            )?;
            let changed = controller.edit_path(a.id, &a.edit)?;
            Ok(json!({
                "changed": changed,
                "nodes": controller.path_nodes(a.id)?,
                "vector_state": controller.vector_state(),
            }))
        }
        Command::PathNodes(a) => Ok(json!({"nodes": controller.path_nodes(a.id)?})),
        Command::VectorState(_) => Ok(json!({"vector_state": controller.vector_state()})),
        Command::VectorBegin(_) => {
            let state = controller.vector_begin()?;
            Ok(json!({"vector_state": state}))
        }
        Command::VectorAddPoint(a) => {
            let state = controller.vector_add_point(a.point, a.handle)?;
            Ok(json!({"vector_state": state}))
        }
        Command::VectorFinish(_) | Command::VectorEscape(_) | Command::VectorDiscard(_) => {
            let result = match command {
                Command::VectorFinish(_) => controller.vector_finish(),
                Command::VectorEscape(_) => controller.vector_escape(),
                _ => controller.vector_discard(),
            };
            let state = result?;
            Ok(json!({"vector_state": state}))
        }
        Command::SetBounds(a) => {
            if let Some(expected_epoch) = a.expected_selection_epoch {
                let selection = controller.vector_state();
                if selection.selection
                    != Some(crate::composition::SelectionTarget::Shape { id: a.id })
                    || selection.selection_epoch != expected_epoch
                {
                    return Err(ActionError::new("selection_changed", "Selection changed"));
                }
            }
            controller.set_bounds(a.id, a.x, a.y, a.width, a.height)?;
            Ok(json!({"document": controller.document()}))
        }
        Command::ResizeRectangleCorner(a) => {
            controller.resize_rectangle_corner(a.id, a.delta_x, a.delta_y, a.lock_aspect)?;
            Ok(json!({"document":controller.document()}))
        }
        Command::ResizeRectangleWidth(a) => {
            controller.resize_rectangle_width(a.id, a.width, a.lock_aspect)?;
            Ok(json!({"document": controller.document()}))
        }
        Command::Delete(a) => {
            controller.delete(a.id)?;
            Ok(json!({"document": controller.document()}))
        }
        Command::Undo(_) => Ok(json!({"changed": controller.undo()})),
        Command::Redo(_) => Ok(json!({"changed": controller.redo()})),
        Command::UndoHistory(_) => Ok(json!(controller.undo_history())),
        Command::SetHistoryPosition(args) => {
            Ok(json!({"changed": controller.set_history_position(args.position)?}))
        }
        Command::ProcessingSettings(args) => {
            let settings = controller.processing_settings(args.id)?;
            Ok(json!({"processing_settings":settings}))
        }
        Command::SetProcessingMode(args) => {
            let changed = controller.set_processing_mode(args.id, args.mode)?;
            Ok(json!({"changed":changed,"document":controller.document()}))
        }
        Command::SetProcessSettings(args) => {
            let changed = controller.set_process_settings(args.id, args.mode, args.settings)?;
            Ok(json!({"changed":changed,"document":controller.document()}))
        }
        Command::PreviewProcessingDocument(args) => {
            let preview = controller.preview_processing_document(args.translation)?;
            Ok(json!({"processing_preview":preview}))
        }
        Command::SetScoreSettings(args) => {
            let changed = controller.set_score_settings(args.id, args.settings)?;
            Ok(json!({"changed": changed, "document": controller.document()}))
        }
        Command::PreviewScoreDocument(args) => {
            let preview = controller.preview_score_document(args.translation)?;
            Ok(json!({"score_preview":preview}))
        }
        Command::PreviewScoreRectangle(args) => {
            let preview =
                controller.preview_score_rectangle(args.id, args.settings, args.translation)?;
            Ok(json!({"score_preview":preview}))
        }
        Command::Preview(_) => {
            require_finished_vector(controller)?;
            Ok(json!({"preview": controller.preview()?}))
        }
        Command::RenderCanvas(args) => render_canvas(controller, args),
        other => Err(ActionError::new(
            "unknown_action",
            format!("Unknown action: {}", other.name()),
        )),
    }
}

/// Read one newline-delimited record without allowing unbounded allocation.
pub fn read_record<R: BufRead>(reader: &mut R) -> io::Result<Option<Result<Vec<u8>, String>>> {
    read_record_with_limit(reader, MAX_LINE_BYTES, "Input line")
}

/// Read one bounded newline-delimited record, draining oversized records so the
/// next command can recover. The delimiter counts toward the byte limit.
pub(crate) fn read_record_with_limit<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
    label: &str,
) -> io::Result<Option<Result<Vec<u8>, String>>> {
    let mut line = Vec::new();
    let mut oversized = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if line.is_empty() && !oversized {
                return Ok(None);
            }
            break;
        }
        let end = available
            .iter()
            .position(|b| *b == b'\n')
            .map_or(available.len(), |i| i + 1);
        if line.len().saturating_add(end) > max_bytes {
            oversized = true;
        } else if !oversized {
            line.extend_from_slice(&available[..end]);
        }
        let has_newline = available[end - 1] == b'\n';
        reader.consume(end);
        if has_newline {
            break;
        }
    }
    if oversized {
        Ok(Some(Err(format!("{label} exceeds {max_bytes} bytes"))))
    } else {
        Ok(Some(Ok(line)))
    }
}

pub(crate) fn paste_decoded_clipboard(
    controller: &mut Controller,
    args: ClipboardPasteArgs,
    fragment: &crate::clipboard::ClipboardFragment,
) -> ActionResult<Value> {
    let result = controller.paste_fragment(fragment, args.placement, &args.expected_guard)?;
    Ok(json!(result))
}
fn write_clipboard_file(path: &str, bytes: &[u8], replace: bool) -> ActionResult<()> {
    if replace {
        return Ok(file_io::write_atomic(path, bytes)?);
    }
    use std::io::Write;
    let mut output = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .map_err(|e| ActionError::new("file_error", e.to_string()))?;
    let result = output.write_all(bytes).and_then(|()| output.sync_all());
    if let Err(error) = result {
        drop(output);
        let _ = std::fs::remove_file(path);
        return Err(ActionError::new("file_error", error.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod record_boundary_tests {
    use super::*;
    use std::io::BufReader;

    #[test]
    fn exact_limit_counts_delimiter_across_small_buffers() {
        let mut reader = BufReader::with_capacity(2, &b"abc\nend"[..]);
        assert_eq!(
            read_record_with_limit(&mut reader, 4, "Input line").unwrap(),
            Some(Ok(b"abc\n".to_vec()))
        );
        assert_eq!(
            read_record_with_limit(&mut reader, 4, "Input line").unwrap(),
            Some(Ok(b"end".to_vec()))
        );
        assert_eq!(
            read_record_with_limit(&mut reader, 4, "Input line").unwrap(),
            None
        );
    }

    #[test]
    fn oversized_record_drains_without_consuming_next_command() {
        let mut reader = BufReader::with_capacity(2, &b"abcde\nok\n"[..]);
        assert_eq!(
            read_record_with_limit(&mut reader, 4, "Session reply").unwrap(),
            Some(Err("Session reply exceeds 4 bytes".into()))
        );
        assert_eq!(
            read_record_with_limit(&mut reader, 4, "Session reply").unwrap(),
            Some(Ok(b"ok\n".to_vec()))
        );
    }

    #[test]
    fn oversized_eof_and_zero_budget_terminate_cleanly() {
        for (bytes, limit) in [(&b"abcde"[..], 4), (&b"\n"[..], 0)] {
            let mut reader = BufReader::with_capacity(2, bytes);
            assert!(
                read_record_with_limit(&mut reader, limit, "Input line")
                    .unwrap()
                    .unwrap()
                    .is_err()
            );
            assert_eq!(
                read_record_with_limit(&mut reader, limit, "Input line").unwrap(),
                None
            );
        }
    }
}

#[cfg(test)]
#[path = "../tests/canonical_sampling_summary/mod.rs"]
mod canonical_sampling_summary_tests;

fn text_guard(
    controller: &Controller,
    args: &crate::command::TextIdArgs,
) -> Result<(), ActionError> {
    composition_guard(
        controller,
        &[crate::composition::SelectionTarget::Shape { id: args.id }],
        args.expected_selection_epoch,
    )
}

/// `snap_position`: the snapped box for a proposed drag position.
fn snap_position(
    document: &crate::model::Document,
    args: crate::command::SnapPositionArgs,
) -> Result<Value, ActionError> {
    let invalid = |message: &str| Err(ActionError::new("invalid_arguments", message));
    if ![args.x, args.y, args.width, args.height, args.tolerance_mm]
        .iter()
        .all(|v| v.is_finite())
        || args.width < 0.
        || args.height < 0.
        || !(0. ..=100.).contains(&args.tolerance_mm)
    {
        return invalid(
            "Give finite coordinates, a size of at least 0 and a tolerance of 0 to 100 mm",
        );
    }
    if args.grid_mm.is_some_and(|g| !g.is_finite() || g < 0.01)
        || args.guides.len() > crate::snapping::MAX_GUIDES
        || args.guides.iter().any(|g| !g.position.is_finite())
    {
        return invalid("Grid spacing must be at least 0.01 mm and guides finite");
    }
    let moving = if args.targets.is_empty() {
        Vec::new()
    } else {
        crate::composition::resolve_targets(document, &args.targets)?
    };
    let snap = crate::snapping::Targets::new(document, &moving, &args.guides, args.grid_mm)
        .snap_box(
            crate::composition::TargetBounds {
                x: args.x,
                y: args.y,
                width: args.width,
                height: args.height,
            },
            args.tolerance_mm,
        );
    Ok(json!({
        "x": args.x + snap.dx,
        "y": args.y + snap.dy,
        "delta_x": snap.dx,
        "delta_y": snap.dy,
        "lines": snap.lines,
    }))
}
