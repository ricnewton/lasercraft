//! Offline, source-preserving material catalogue for the owner's Studio snapshot.
//! Importing never contacts a server or a device. Applying a recipe to a document is
//! deliberately owned by the controller, not by this module.

use crate::model::{ProcessSettings, ProcessingMode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const MAX_MATERIALS: usize = 10_000;
const MAX_RECIPES: usize = 100_000;
const MAX_FILE_BYTES: u64 = 2_000_000;
const MAX_TOTAL_BYTES: u64 = 150_000_000;
const CACHE_FORMAT: u32 = 1;
/// Channel of the materials Lasercraft ships itself. Every other record is xTool's.
const STARTER_CHANNEL: &str = "lasercraft";
/// Starter set for a fresh install. `provenance.request.sources` in the file
/// records where each material's recipe values came from.
const STARTER_MATERIALS: &str = include_str!("../assets/materials/starter-m1-ultra-20w.json");

pub fn is_public_material_url(url: &str) -> bool {
    if url.len() > 4096 {
        return false;
    }
    let Ok(uri) = url.parse::<http::Uri>() else {
        return false;
    };
    uri.scheme_str() == Some("https")
        && matches!(
            uri.authority().map(|a| a.as_str()),
            Some("image-res.xtool.com" | "storage-us.atomm.com")
        )
        && uri.path().starts_with("/resource/")
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CatalogError {
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Invalid(String),
    #[error("no exact material recipe matches")]
    MissingExactMatch,
    #[error("multiple exact material recipes match: {0:?}")]
    Ambiguous(Vec<i64>),
}

fn invalid(message: impl Into<String>) -> CatalogError {
    CatalogError::Invalid(message.into())
}
fn io(error: std::io::Error) -> CatalogError {
    CatalogError::Io(error.to_string())
}
fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>, CatalogError> {
    let metadata = fs::symlink_metadata(path).map_err(io)?;
    if !metadata.file_type().is_file() || metadata.len() > max {
        return Err(invalid(format!(
            "source file is not a bounded regular file: {}",
            path.display()
        )));
    }
    fs::read(path).map_err(io)
}
fn value_id(value: &Value) -> Result<i64, CatalogError> {
    value
        .get("id")
        .and_then(Value::as_i64)
        .filter(|id| *id >= 0)
        .ok_or_else(|| invalid("material or recipe ID is missing or invalid"))
}
fn code<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.get("code")?.as_str()
}
fn required_string<'a>(value: &'a Value, key: &str) -> Result<&'a str, CatalogError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| invalid(format!("missing source provenance: {key}")))
}
fn recipe_rows(detail: &Value) -> Result<&[Value], CatalogError> {
    match detail.get("machineParas") {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(rows)) => Ok(rows),
        _ => Err(invalid("detail machineParas is neither an array nor null")),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceProvenance {
    pub app_version: String,
    pub extension_version: String,
    pub started_at_utc: String,
    pub finished_at_utc: String,
    pub list_url: String,
    pub detail_url_template: String,
    pub request: Value,
    pub source_manifest_sha256: String,
    pub material_count: usize,
    pub recipe_count: usize,
    /// This applies only to the captured request, never to all xTool devices.
    pub complete_for_query: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MaterialRecord {
    pub id: i64,
    /// Entire list item, including untranslated names and media references.
    pub raw_list: Value,
    /// Entire detail object, including unsupported fields and modes.
    pub raw_detail: Value,
    pub source_list_sha256: String,
    pub source_detail_sha256: String,
}

impl MaterialRecord {
    /// Primary material photograph, not an example process effect or shop link.
    pub fn thumbnail_url(&self) -> Option<&str> {
        [&self.raw_detail, &self.raw_list]
            .into_iter()
            .filter_map(|record| record["images"].as_array())
            .flatten()
            .filter_map(Value::as_str)
            .find(|url| is_public_material_url(url))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Catalogue {
    pub provenance: SourceProvenance,
    pub materials: Vec<MaterialRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Thickness {
    /// Studio's zero means the material supplies no new thickness in its merge path.
    Unspecified,
    /// Canonical exact decimal from the source numeric value; source unit not inferred here.
    SourceDecimal(#[schemars(length(min = 1, max = 80))] String),
}

impl Thickness {
    pub fn from_source(value: &Value) -> Result<Self, CatalogError> {
        let number = value
            .as_number()
            .ok_or_else(|| invalid("detail thickness is not numeric"))?;
        let decimal = canonical_decimal(&number.to_string())?;
        if decimal == "0" {
            Ok(Self::Unspecified)
        } else {
            Ok(Self::SourceDecimal(decimal))
        }
    }
    pub fn measured(input: &str) -> Result<Self, CatalogError> {
        let decimal = canonical_decimal(input)?;
        if decimal == "0" {
            return Err(invalid(
                "zero is an unspecified source thickness, not a measured sheet",
            ));
        }
        Ok(Self::SourceDecimal(decimal))
    }
}

fn canonical_decimal(input: &str) -> Result<String, CatalogError> {
    if input.len() > 48 || input.is_empty() || input.starts_with('-') || input.starts_with('+') {
        return Err(invalid("thickness is not a nonnegative bounded decimal"));
    }
    let (base, exp) = input
        .split_once(['e', 'E'])
        .map_or((input, 0i32), |(a, b)| {
            (a, b.parse::<i32>().unwrap_or(i32::MAX))
        });
    if !(-24..=24).contains(&exp) {
        return Err(invalid("thickness exponent is out of range"));
    }
    let mut parts = base.split('.');
    let whole = parts.next().unwrap_or("");
    let fractional = parts.next().unwrap_or("");
    if parts.next().is_some()
        || whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || (base.contains('.') && fractional.is_empty())
        || !fractional.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(invalid("thickness is not a decimal"));
    }
    let mut digits = format!("{whole}{fractional}");
    let point = whole.len() as i32 + exp;
    if point < 0 {
        digits = format!("{}{digits}", "0".repeat((-point) as usize));
    }
    let decimal = if point <= 0 {
        format!("0.{digits}")
    } else if point as usize >= digits.len() {
        format!("{digits}{}", "0".repeat(point as usize - digits.len()))
    } else {
        format!(
            "{}.{}",
            &digits[..point as usize],
            &digits[point as usize..]
        )
    };
    let (whole, fractional) = decimal.split_once('.').unwrap_or((&decimal, ""));
    let whole = whole.trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let fractional = fractional.trim_end_matches('0');
    Ok(if fractional.is_empty() {
        whole.to_owned()
    } else {
        format!("{whole}.{fractional}")
    })
}

/// A present code that may be null.
fn nullable_code(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    generator.subschema_for::<Option<String>>()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeKey {
    #[schemars(range(min = 0))]
    pub material_id: i64,
    #[schemars(length(min = 1, max = 128))]
    pub device_code: String,
    #[schemars(length(min = 1, max = 128))]
    pub head_code: String,
    #[schemars(schema_with = "nullable_code", length(min = 1, max = 128))]
    pub laser_source_code: Option<String>,
    #[schemars(length(min = 1, max = 128))]
    pub laser_power_code: String,
    #[schemars(length(min = 1, max = 128))]
    pub processing_mode: String,
    #[schemars(length(min = 1, max = 128))]
    pub processing_type: String,
    pub thickness: Thickness,
    #[schemars(schema_with = "nullable_code", length(min = 1, max = 128))]
    pub plan_type: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SupportedProjection {
    pub mode: Option<ProcessingMode>,
    pub settings: Option<ProcessSettings>,
    /// Field names are retained even when their values are false/zero/null.
    pub unmodelled_fields: Vec<String>,
    /// Non-default processing values that the current Score/Cut model cannot apply.
    pub active_unmodelled_fields: Vec<String>,
    /// Preserved raw fields excluded by the characterized device material adapter.
    pub excluded_by_device_projection: Vec<String>,
    pub unsupported_reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecipeVariant {
    pub id: i64,
    pub key: RecipeKey,
    pub projection: SupportedProjection,
    pub raw: Value,
}

impl RecipeVariant {
    /// SHA-256 of serde_json's normalized serialization of the retained raw row.
    pub fn normalized_recipe_sha256(&self) -> Result<String, CatalogError> {
        let bytes = serde_json::to_vec(&self.raw).map_err(|e| invalid(e.to_string()))?;
        Ok(sha256(&bytes))
    }
}

/// The `archCode` of every M1 Ultra laser row that has one.
pub(crate) const GANTRY_ARCHITECTURE: &str = "laser-frame";

fn projection(row: &Value, key: &RecipeKey) -> SupportedProjection {
    const MODELLED: &[&str] = &[
        "id",
        "materialId",
        "deviceMode",
        "processHead",
        "laserPower",
        "laserSource",
        "processingMode",
        "processingType",
        "planType",
        "power",
        "speed",
        "repeat",
    ];
    let mut unmodelled_fields = row.as_object().map_or_else(Vec::new, |fields| {
        fields
            .keys()
            .filter(|name| !MODELLED.contains(&name.as_str()))
            .cloned()
            .collect()
    });
    unmodelled_fields.sort();
    // These describe the catalogue entry or optional recommendation matrix, not
    // the selected processing parameters. Preserve them in `raw` either way.
    const METADATA: &[&str] = &[
        "name",
        "isDefault",
        "isCreator",
        "supportMatrix",
        "matrixInfo",
        "supportWhiteModel",
        "uuid",
    ];
    // The pinned M1 adapter projects only keys in its vector default object.
    // Neither cutoff nor minPower belongs to that object. Accept only this
    // characterized pair, retaining provenance; no new power mode is emitted.
    let known_m1_cutoff = key.device_code == "ZH009"
        && key.head_code == "LASER"
        && key.laser_source_code.as_deref() == Some("blue")
        && matches!(key.laser_power_code.as_str(), "10" | "20")
        && key.processing_mode == "LASER_PLANE"
        && matches!(
            key.processing_type.as_str(),
            "VECTOR_ENGRAVING" | "VECTOR_CUTTING"
        )
        && row.get("powerCutoffType").and_then(Value::as_str) == Some("FOLLOW_ACTUALLY_POWER")
        && row.get("minPower").and_then(Value::as_f64) == Some(0.0)
        && ["powerCutoff", "powerCutoffValue"]
            .iter()
            .all(|name| row.get(*name).is_none_or(is_inert_processing_value));
    let excluded_by_device_projection = if known_m1_cutoff {
        vec!["minPower".to_owned(), "powerCutoffType".to_owned()]
    } else {
        Vec::new()
    };
    let active_unmodelled_fields: Vec<String> = unmodelled_fields
        .iter()
        .filter(|name| {
            !METADATA.contains(&name.as_str())
                && !(name.as_str() == "archCode" && row["archCode"] == GANTRY_ARCHITECTURE)
                && !excluded_by_device_projection.contains(name)
                && row
                    .get(name.as_str())
                    .is_some_and(|value| !is_inert_processing_value(value))
        })
        .cloned()
        .collect();
    let mode = match (
        key.processing_mode.as_str(),
        key.head_code.as_str(),
        key.processing_type.as_str(),
    ) {
        ("LASER_PLANE", "LASER", "VECTOR_ENGRAVING") => Some(ProcessingMode::Score),
        ("LASER_PLANE", "LASER", "VECTOR_CUTTING") => Some(ProcessingMode::Cut),
        _ => None,
    };
    let (settings, unsupported_reason) = if mode.is_some() && !active_unmodelled_fields.is_empty() {
        (
            None,
            Some(format!(
                "active processing fields are not modelled: {}",
                active_unmodelled_fields.join(", ")
            )),
        )
    } else if mode.is_some() {
        let values = (
            row.get("power").and_then(Value::as_f64),
            row.get("speed").and_then(Value::as_f64),
            row.get("repeat").and_then(Value::as_u64),
        );
        if let (Some(power_percent), Some(speed_mm_s), Some(passes)) = values {
            if let Ok(passes) = u8::try_from(passes) {
                let settings = ProcessSettings {
                    power_percent,
                    speed_mm_s,
                    passes,
                    cut_options: Default::default(),
                };
                if settings.validate().is_ok() {
                    (Some(settings), None)
                } else {
                    (
                        None,
                        Some(
                            "recipe power, speed, or passes exceeds current Score/Cut bounds"
                                .into(),
                        ),
                    )
                }
            } else {
                (
                    None,
                    Some("recipe passes exceeds current Score/Cut bounds".into()),
                )
            }
        } else {
            (
                None,
                Some("recipe power, speed, or passes is missing or invalid".into()),
            )
        }
    } else {
        (
            None,
            Some(
                "process mode, type, or head is not supported by current Score/Cut settings".into(),
            ),
        )
    };
    SupportedProjection {
        mode,
        settings,
        unmodelled_fields,
        active_unmodelled_fields,
        excluded_by_device_projection,
        unsupported_reason,
    }
}

fn is_inert_processing_value(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(value) => !value,
        Value::Number(value) => value.as_f64() == Some(0.0),
        Value::String(value) => value.is_empty(),
        Value::Array(_) | Value::Object(_) => false,
    }
}

impl Catalogue {
    /// Identity of the canonical serialized snapshot used by CatalogueCache.
    pub fn snapshot_sha256(&self) -> Result<String, CatalogError> {
        let bytes = serde_json::to_vec(self).map_err(|e| invalid(e.to_string()))?;
        Ok(sha256(&bytes))
    }
    pub fn material(&self, id: i64) -> Option<&MaterialRecord> {
        self.materials
            .binary_search_by_key(&id, |record| record.id)
            .ok()
            .map(|index| &self.materials[index])
    }
    pub fn search(
        &self,
        query: &str,
        offset: usize,
        limit: usize,
    ) -> Result<(usize, Vec<&MaterialRecord>), CatalogError> {
        self.search_filtered(query, offset, limit, |_| Ok(true))
    }
    pub fn search_filtered(
        &self,
        query: &str,
        offset: usize,
        limit: usize,
        filter: impl FnMut(&MaterialRecord) -> Result<bool, CatalogError>,
    ) -> Result<(usize, Vec<&MaterialRecord>), CatalogError> {
        self.search_filtered_ordered(query, offset, limit, &[], filter)
    }
    /// Apply an optional recent-ID ordering before filtering and pagination.
    /// Unlisted records retain catalogue identity order.
    pub fn search_filtered_ordered(
        &self,
        query: &str,
        offset: usize,
        limit: usize,
        order: &[i64],
        mut filter: impl FnMut(&MaterialRecord) -> Result<bool, CatalogError>,
    ) -> Result<(usize, Vec<&MaterialRecord>), CatalogError> {
        if limit == 0 || limit > 100 || query.len() > 200 {
            return Err(invalid("invalid catalogue page request"));
        }
        let needle = query.to_lowercase();
        let mut total = 0;
        let mut page = Vec::new();
        let mut records: Vec<_> = self.materials.iter().collect();
        if !order.is_empty() {
            let ranks: std::collections::HashMap<_, _> = order
                .iter()
                .enumerate()
                .map(|(rank, id)| (*id, rank))
                .collect();
            records.sort_by_key(|record| ranks.get(&record.id).copied().unwrap_or(usize::MAX));
        }
        for record in records {
            let name_matches = needle.is_empty()
                || [&record.raw_detail, &record.raw_list]
                    .into_iter()
                    .any(|source| {
                        source
                            .get("name")
                            .and_then(Value::as_object)
                            .is_some_and(|names| {
                                names.values().any(|name| {
                                    name.as_str()
                                        .is_some_and(|s| s.to_lowercase().contains(&needle))
                                })
                            })
                    })
                || record.id.to_string() == needle;
            if name_matches && filter(record)? {
                if total >= offset && page.len() < limit {
                    page.push(record);
                }
                total += 1;
            }
        }
        Ok((total, page))
    }
    pub fn variants(&self, material_id: i64) -> Result<Vec<RecipeVariant>, CatalogError> {
        let record = self
            .material(material_id)
            .ok_or(CatalogError::MissingExactMatch)?;
        let thickness = Thickness::from_source(&record.raw_detail["thickness"])?;
        let rows = recipe_rows(&record.raw_detail)?;
        rows.iter()
            .map(|row| {
                let key = RecipeKey {
                    material_id,
                    device_code: code(row, "deviceMode").unwrap_or("").into(),
                    head_code: code(row, "processHead").unwrap_or("").into(),
                    laser_source_code: code(row, "laserSource").map(str::to_owned),
                    laser_power_code: code(row, "laserPower").unwrap_or("").into(),
                    processing_mode: code(row, "processingMode").unwrap_or("").into(),
                    processing_type: code(row, "processingType").unwrap_or("").into(),
                    thickness: thickness.clone(),
                    plan_type: row
                        .get("planType")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                };
                let id = value_id(row)?;
                Ok(RecipeVariant {
                    id,
                    projection: projection(row, &key),
                    key,
                    raw: row.clone(),
                })
            })
            .collect()
    }
    pub fn resolve_exact(
        &self,
        key: &RecipeKey,
        variant_id: Option<i64>,
    ) -> Result<RecipeVariant, CatalogError> {
        let mut matches: Vec<_> = self
            .variants(key.material_id)?
            .into_iter()
            .filter(|variant| variant.key == *key && variant_id.is_none_or(|id| id == variant.id))
            .collect();
        match matches.len() {
            0 => Err(CatalogError::MissingExactMatch),
            1 => Ok(matches.remove(0)),
            _ => Err(CatalogError::Ambiguous(
                matches.iter().map(|variant| variant.id).collect(),
            )),
        }
    }
}

fn checked_hash(path: &Path, expected: &str, budget: &mut u64) -> Result<Vec<u8>, CatalogError> {
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("source hash is not SHA-256 hex"));
    }
    let bytes = read_bounded(path, MAX_FILE_BYTES)?;
    *budget = budget
        .checked_add(bytes.len() as u64)
        .ok_or_else(|| invalid("source size overflow"))?;
    if *budget > MAX_TOTAL_BYTES {
        return Err(invalid("source snapshot exceeds size limit"));
    }
    if sha256(&bytes) != expected.to_ascii_lowercase() {
        return Err(invalid(format!("source hash mismatch: {}", path.display())));
    }
    Ok(bytes)
}

/// Import a complete snapshot emitted by the private read-only acquisition script.
/// Every page and detail is checked against the source manifest before use.
pub fn import_snapshot(root: &Path) -> Result<Catalogue, CatalogError> {
    let manifest_bytes = read_bounded(&root.join("manifest.json"), MAX_FILE_BYTES)?;
    let manifest: Value =
        serde_json::from_slice(&manifest_bytes).map_err(|e| invalid(e.to_string()))?;
    if manifest["complete_for_query"] != true {
        return Err(invalid("source query is incomplete"));
    }
    let total = manifest["list_total"]
        .as_u64()
        .ok_or_else(|| invalid("missing list total"))? as usize;
    if total == 0 || total > MAX_MATERIALS {
        return Err(invalid("material count outside bounds"));
    }
    let ids = manifest["official_ids"]
        .as_array()
        .ok_or_else(|| invalid("missing official IDs"))?;
    if ids.len() != total {
        return Err(invalid("official ID count mismatch"));
    }
    let mut expected_ids = HashSet::new();
    for value in ids {
        let id = value
            .as_i64()
            .filter(|id| *id >= 0)
            .ok_or_else(|| invalid("invalid official ID"))?;
        if !expected_ids.insert(id) {
            return Err(invalid("duplicate official ID"));
        }
    }
    let pages = manifest["pages"]
        .as_array()
        .ok_or_else(|| invalid("missing page hashes"))?;
    let page_size = manifest["request"]["pageSize"]
        .as_u64()
        .filter(|n| (1..=1_000).contains(n))
        .ok_or_else(|| invalid("invalid source page size"))? as usize;
    if pages.len() != total.div_ceil(page_size) {
        return Err(invalid("source page count mismatch"));
    }
    let detail_meta = manifest["details"]
        .as_object()
        .ok_or_else(|| invalid("missing detail hashes"))?;
    if detail_meta.len() != total
        || !manifest["failures"]
            .as_object()
            .is_some_and(serde_json::Map::is_empty)
    {
        return Err(invalid("source details are missing or failed"));
    }
    let mut budget = manifest_bytes.len() as u64;
    let mut list_by_id = BTreeMap::new();
    let mut list_hash_by_id = BTreeMap::new();
    for (index, page) in pages.iter().enumerate() {
        let number = index + 1;
        if page["page"].as_u64() != Some(number as u64) {
            return Err(invalid("nonsequential source pages"));
        }
        let hash = page["sha256"]
            .as_str()
            .ok_or_else(|| invalid("missing page hash"))?;
        let bytes = checked_hash(
            &root.join(format!("list/{number:04}.json")),
            hash,
            &mut budget,
        )?;
        let response: Value = serde_json::from_slice(&bytes).map_err(|e| invalid(e.to_string()))?;
        let rows = response["data"]["materials"]
            .as_array()
            .ok_or_else(|| invalid("missing page materials"))?;
        let paging = &response["data"]["pagination"];
        if response["code"] != 0
            || paging["current"].as_u64() != Some(number as u64)
            || paging["total"].as_u64() != Some(total as u64)
            || paging["pageSize"].as_u64() != Some(page_size as u64)
            || page["count"].as_u64() != Some(rows.len() as u64)
            || rows.len() != (total - (number - 1) * page_size).min(page_size)
        {
            return Err(invalid("page metadata mismatch"));
        }
        for row in rows {
            let id = value_id(row)?;
            if row["channel"] != "xtool"
                || !expected_ids.contains(&id)
                || list_by_id.insert(id, row.clone()).is_some()
            {
                return Err(invalid("unexpected or duplicate list material"));
            }
            list_hash_by_id.insert(id, hash.to_owned());
        }
    }
    if list_by_id.len() != total {
        return Err(invalid("missing list materials"));
    }
    let mut materials = Vec::with_capacity(total);
    let mut recipe_count = 0usize;
    for (id, raw_list) in list_by_id {
        let meta = detail_meta
            .get(&id.to_string())
            .ok_or_else(|| invalid("missing detail manifest entry"))?;
        let hash = meta["sha256"]
            .as_str()
            .ok_or_else(|| invalid("missing detail hash"))?;
        let bytes = checked_hash(&root.join(format!("detail/{id}.json")), hash, &mut budget)?;
        let response: Value = serde_json::from_slice(&bytes).map_err(|e| invalid(e.to_string()))?;
        let raw_detail = response["data"].clone();
        let rows = recipe_rows(&raw_detail)?;
        if response["code"] != 0
            || value_id(&raw_detail)? != id
            || raw_detail["channel"] != "xtool"
            || rows.len() as u64 != meta["machine_paras"].as_u64().unwrap_or(u64::MAX)
            || meta["channel"] != "xtool"
        {
            return Err(invalid("detail identity or recipe count mismatch"));
        }
        Thickness::from_source(&raw_detail["thickness"])?;
        recipe_count = recipe_count
            .checked_add(rows.len())
            .ok_or_else(|| invalid("recipe count overflow"))?;
        if recipe_count > MAX_RECIPES {
            return Err(invalid("too many recipes"));
        }
        materials.push(MaterialRecord {
            id,
            raw_list,
            raw_detail,
            source_list_sha256: list_hash_by_id[&id].clone(),
            source_detail_sha256: hash.to_owned(),
        });
    }
    let provenance = SourceProvenance {
        app_version: required_string(&manifest, "app_version")?.into(),
        extension_version: required_string(&manifest, "extension_version")?.into(),
        started_at_utc: required_string(&manifest, "started_at_utc")?.into(),
        finished_at_utc: required_string(&manifest, "finished_at_utc")?.into(),
        list_url: required_string(&manifest, "list_url")?.into(),
        detail_url_template: required_string(&manifest, "detail_url_template")?.into(),
        request: manifest["request"].clone(),
        source_manifest_sha256: sha256(&manifest_bytes),
        material_count: total,
        recipe_count,
        complete_for_query: true,
    };
    let catalogue = Catalogue {
        provenance,
        materials,
    };
    catalogue.validate()?;
    Ok(catalogue)
}

impl Catalogue {
    pub fn validate(&self) -> Result<(), CatalogError> {
        if self.materials.is_empty()
            || self.materials.len() != self.provenance.material_count
            || self.materials.len() > MAX_MATERIALS
        {
            return Err(invalid("cache coverage mismatch"));
        }
        let mut previous = None;
        let mut recipes = 0usize;
        for record in &self.materials {
            if previous.is_some_and(|id| record.id <= id)
                || value_id(&record.raw_detail)? != record.id
                || value_id(&record.raw_list)? != record.id
                || !matches!(
                    record.raw_detail["channel"].as_str(),
                    Some("xtool" | STARTER_CHANNEL)
                )
            {
                return Err(invalid("cache material identity mismatch"));
            }
            previous = Some(record.id);
            let rows = recipe_rows(&record.raw_detail)?;
            for row in rows {
                value_id(row)?;
            }
            recipes += rows.len();
            Thickness::from_source(&record.raw_detail["thickness"])?;
        }
        if recipes != self.provenance.recipe_count || recipes > MAX_RECIPES {
            return Err(invalid("cache recipe count mismatch"));
        }
        Ok(())
    }

    /// A bare exported snapshot, such as a tracked fixture or the bundled starter
    /// set: no cache envelope or checksum. An export may hold only part of the
    /// query it was captured from, so its counts are those of the records present
    /// and such a part is not complete for that query.
    fn from_export(value: Value) -> Result<Self, CatalogError> {
        let mut catalogue: Self =
            serde_json::from_value(value).map_err(|e| invalid(e.to_string()))?;
        let recipes = catalogue
            .materials
            .iter()
            .map(|record| recipe_rows(&record.raw_detail).map(<[Value]>::len))
            .sum::<Result<usize, _>>()?;
        let source = &mut catalogue.provenance;
        if source.material_count != catalogue.materials.len() || source.recipe_count != recipes {
            source.material_count = catalogue.materials.len();
            source.recipe_count = recipes;
            source.complete_for_query = false;
        }
        catalogue.validate()?;
        Ok(catalogue)
    }
}

/// Birch plywood from a captured xTool record, and MDF, black acrylic and card
/// with estimated recipes, all for the M1 Ultra 20 W laser.
pub fn starter_catalogue() -> Result<Catalogue, CatalogError> {
    Catalogue::from_export(
        serde_json::from_str(STARTER_MATERIALS).map_err(|e| invalid(e.to_string()))?,
    )
}

#[derive(Serialize, Deserialize)]
struct CacheFile {
    format: u32,
    snapshot_sha256: String,
    snapshot: Catalogue,
}

pub struct CatalogueCache {
    path: PathBuf,
}
impl CatalogueCache {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
    /// Load this app's checksummed cache, or a bare exported snapshot.
    pub fn load(&self) -> Result<Catalogue, CatalogError> {
        let bytes = read_bounded(&self.path, MAX_TOTAL_BYTES)?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|e| invalid(e.to_string()))?;
        if value.get("snapshot").is_none() {
            return Catalogue::from_export(value);
        }
        let file: CacheFile = serde_json::from_value(value).map_err(|e| invalid(e.to_string()))?;
        if file.format != CACHE_FORMAT {
            return Err(invalid("unsupported catalogue cache format"));
        }
        if file.snapshot.snapshot_sha256()? != file.snapshot_sha256 {
            return Err(invalid("catalogue cache checksum mismatch"));
        }
        file.snapshot.validate()?;
        Ok(file.snapshot)
    }
    /// Validate first, then atomically replace one local file. Validation, staging
    /// and rename failures preserve the previous cache. A directory-sync error
    /// can occur after replacement; this is not a rollback guarantee.
    pub fn replace(&self, snapshot: &Catalogue) -> Result<(), CatalogError> {
        snapshot.validate()?;
        let snapshot_bytes = serde_json::to_vec(snapshot).map_err(|e| invalid(e.to_string()))?;
        if snapshot_bytes.len() as u64 > MAX_TOTAL_BYTES {
            return Err(invalid("catalogue cache exceeds size limit"));
        }
        let file = json!({"format": CACHE_FORMAT, "snapshot_sha256": snapshot.snapshot_sha256()?, "snapshot": snapshot});
        let bytes = serde_json::to_vec(&file).map_err(|e| invalid(e.to_string()))?;
        let parent = self
            .path
            .parent()
            .ok_or_else(|| invalid("catalogue cache path has no parent"))?;
        fs::create_dir_all(parent).map_err(io)?;
        // The shared stage reserves a unique name and cleans up only a file it
        // successfully created. A collision must never unlink another writer.
        crate::io::write_atomic(&self.path, &bytes).map_err(|e| CatalogError::Io(e.to_string()))?;
        crate::io::sync_directory(parent).map_err(io)
    }
}
