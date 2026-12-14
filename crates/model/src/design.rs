//! Versioned, bounded aggregate format for a saved design containing sheets.
use crate::{
    model::{Document, DocumentError, MAX_FILE_BYTES, normalize_project_name},
    project::{self, ContainerAssets, ProjectError},
    raster,
    text::{FontRegistry, SavedOutlines},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

pub const DESIGN_FORMAT: &str = "lasercraft-design";
pub const DESIGN_VERSION: u32 = 1;
pub const MAX_SHEETS: usize = 100;
pub const MAX_SHEET_NAME_CHARS: usize = 128;

#[derive(Clone, Debug, PartialEq)]
pub struct Design {
    pub format: String,
    pub version: u32,
    pub name: Option<String>,
    pub active_sheet_id: u64,
    pub sheets: Vec<DesignSheet>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DesignSheet {
    pub id: u64,
    pub name: String,
    /// Persisted process template for future objects on this sheet (shape_id = 0).
    pub processing_defaults: crate::material_context::VectorAssignment,
    pub document: Document,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum DesignError {
    #[error("Invalid design")]
    Invalid,
    #[error("Design resource limit reached")]
    ResourceLimit,
    #[error("Unsupported design format")]
    UnsupportedFormat,
    #[error("Unsupported design version {0}")]
    UnsupportedVersion(u64),
    #[error(transparent)]
    Project(ProjectError),
}

impl crate::ErrorCode for DesignError {
    fn code(&self) -> &'static str {
        match self {
            Self::Invalid => "invalid_design",
            Self::ResourceLimit => "design_resource_limit",
            Self::UnsupportedFormat => "unsupported_design_format",
            Self::UnsupportedVersion(_) => "unsupported_design_version",
            Self::Project(error) => error.code(),
        }
    }
}
impl From<ProjectError> for DesignError {
    fn from(value: ProjectError) -> Self {
        match value {
            ProjectError::ResourceLimit => Self::ResourceLimit,
            other => Self::Project(other),
        }
    }
}

#[derive(Serialize)]
struct DesignMetadata<'a> {
    format: &'static str,
    version: u32,
    name: &'a Option<String>,
    active_sheet_id: u64,
    sheets: Vec<SheetMetadata<'a>>,
}

#[derive(Serialize)]
struct SheetMetadata<'a> {
    id: u64,
    name: &'a str,
    processing_defaults: &'a crate::material_context::VectorAssignment,
    document: &'a Document,
}

#[derive(Serialize)]
struct DirtyMetadata<'a> {
    format: &'static str,
    version: u32,
    name: &'a Option<String>,
    sheets: Vec<SheetMetadata<'a>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DesignMetadataOwned {
    format: String,
    version: u32,
    #[serde(default)]
    name: Option<String>,
    active_sheet_id: u64,
    sheets: Vec<SheetMetadataOwned>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SheetMetadataOwned {
    id: u64,
    name: String,
    processing_defaults: crate::material_context::VectorAssignment,
    document: Box<serde_json::value::RawValue>,
}

/// The top-level keys that tell a design from a bare document, read without
/// building the whole JSON tree.
#[derive(Deserialize)]
struct DesignProbe {
    format: Option<String>,
    version: Option<Value>,
    sheets: Option<serde::de::IgnoredAny>,
    active_sheet_id: Option<serde::de::IgnoredAny>,
}

impl Design {
    pub fn validate(&self) -> Result<(), DesignError> {
        self.validate_full().map(|_| ())
    }

    fn validate_structure(&self) -> Result<(), DesignError> {
        if self.format != DESIGN_FORMAT {
            return Err(DesignError::UnsupportedFormat);
        }
        if self.version != DESIGN_VERSION {
            return Err(DesignError::UnsupportedVersion(u64::from(self.version)));
        }
        if self.sheets.is_empty() || self.sheets.len() > MAX_SHEETS {
            return Err(DesignError::Invalid);
        }
        if let Some(name) = &self.name {
            let normalized = normalize_project_name(name).map_err(|_| DesignError::Invalid)?;
            if normalized != *name {
                return Err(DesignError::Invalid);
            }
        }
        let mut ids = std::collections::HashSet::with_capacity(self.sheets.len());
        let mut active_found = false;
        for sheet in &self.sheets {
            if sheet.id == 0 || !ids.insert(sheet.id) || !valid_sheet_name(&sheet.name) {
                return Err(DesignError::Invalid);
            }
            active_found |= sheet.id == self.active_sheet_id;
            if sheet.document.name.is_some() {
                return Err(DesignError::Invalid);
            }
            if sheet.processing_defaults.shape_id != 0 {
                return Err(DesignError::Invalid);
            }
            sheet
                .processing_defaults
                .validate()
                .map_err(|_| DesignError::Invalid)?;
        }
        if !active_found {
            return Err(DesignError::Invalid);
        }
        Ok(())
    }

    fn validate_full(&self) -> Result<(Vec<u8>, ContainerAssets), DesignError> {
        let aggregate = self.validate_hydrated()?;
        for sheet in &self.sheets {
            sheet
                .document
                .validate()
                .map_err(|e| DesignError::Project(ProjectError::Document(e)))?;
        }
        Ok(aggregate)
    }

    /// Aggregate admission (structure, metadata size, shared assets) for a
    /// design whose sheet documents were each validated on the path that made
    /// them: the controller's own sheets, plus a candidate it just validated.
    pub fn validate_aggregate(&self) -> Result<(), DesignError> {
        self.validate_hydrated().map(|_| ())
    }

    /// Structural/aggregate admission for docs already hydrated and validated by the model loader.
    fn validate_hydrated(&self) -> Result<(Vec<u8>, ContainerAssets), DesignError> {
        self.validate_structure()?;
        let metadata = serialize_metadata(self, false)?;
        let assets = union_assets(self.sheets.iter().map(|sheet| &sheet.document))?;
        Ok((metadata, assets))
    }

    /// Deterministic content metadata for dirty comparison; tab activation is navigation only.
    pub fn dirty_metadata(&self) -> Result<Vec<u8>, DesignError> {
        self.validate_full()?;
        self.comparison_metadata()
    }

    /// Read-only comparison of a controller-owned, already validated design.
    /// File admission and encoding still use full validation. Avoid revalidating
    /// every object and serializing the archive twice on each UI status poll.
    pub fn comparison_metadata(&self) -> Result<Vec<u8>, DesignError> {
        serialize_metadata(self, true)
    }
}

/// Trim a user-entered sheet name and validate its persisted length and characters.
pub fn normalize_sheet_name(name: &str) -> Result<String, DocumentError> {
    let normalized = name.trim();
    if normalized.is_empty()
        || normalized.chars().count() > MAX_SHEET_NAME_CHARS
        || normalized.chars().any(char::is_control)
    {
        return Err(format!("Sheet name must contain 1–{MAX_SHEET_NAME_CHARS} characters").into());
    }
    Ok(normalized.to_owned())
}

fn valid_sheet_name(name: &str) -> bool {
    normalize_sheet_name(name).is_ok_and(|normalized| normalized == name)
}

/// The design's JSON metadata, refused as soon as it passes `MAX_FILE_BYTES`.
fn serialize_metadata(design: &Design, dirty: bool) -> Result<Vec<u8>, DesignError> {
    struct Capped(Vec<u8>);
    impl std::io::Write for Capped {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.0.len() + bytes.len() > MAX_FILE_BYTES {
                return Err(std::io::Error::other("design metadata limit"));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let sheets = design
        .sheets
        .iter()
        .map(|sheet| SheetMetadata {
            id: sheet.id,
            name: &sheet.name,
            processing_defaults: &sheet.processing_defaults,
            document: &sheet.document,
        })
        .collect();
    let mut out = Capped(Vec::new());
    if dirty {
        serde_json::to_writer(
            &mut out,
            &DirtyMetadata {
                format: DESIGN_FORMAT,
                version: DESIGN_VERSION,
                name: &design.name,
                sheets,
            },
        )
    } else {
        serde_json::to_writer(
            &mut out,
            &DesignMetadata {
                format: DESIGN_FORMAT,
                version: DESIGN_VERSION,
                name: &design.name,
                active_sheet_id: design.active_sheet_id,
                sheets,
            },
        )
    }
    .map_err(|e| {
        if e.is_io() {
            DesignError::ResourceLimit
        } else {
            DesignError::Invalid
        }
    })?;
    Ok(out.0)
}

/// Encode every sheet in one bounded archive, with identical raster assets deduplicated.
pub fn encode_design(design: &Design) -> Result<Vec<u8>, DesignError> {
    let (metadata, assets) = design.validate_full()?;
    let outlines = design
        .sheets
        .iter()
        .flat_map(|sheet| sheet.document.saved_outlines())
        .collect();
    project::encode_container("document.json", &metadata, &assets, &outlines).map_err(Into::into)
}

/// Check the images of `documents`, the sheets of one design, against the
/// design's shared image budget.
pub fn validate_shared_assets<'a>(
    documents: impl IntoIterator<Item = &'a Document>,
) -> Result<(), DesignError> {
    union_assets(documents).map(drop)
}

fn union_assets<'a>(
    documents: impl IntoIterator<Item = &'a Document>,
) -> Result<ContainerAssets, DesignError> {
    let mut union: ContainerAssets = HashMap::new();
    for document in documents {
        for (hash, asset) in raster::assets(document).map_err(ProjectError::from)? {
            if let Some(existing) = union.get(&hash) {
                if existing.info() != asset.info() {
                    return Err(DesignError::Project(ProjectError::Raster(
                        raster::RasterError::AssetMismatch,
                    )));
                }
            } else {
                union.insert(hash, asset);
            }
        }
    }
    validate_asset_budget(&union)?;
    Ok(union)
}

fn validate_asset_budget(assets: &ContainerAssets) -> Result<(), DesignError> {
    if assets.len() > raster::MAX_ASSETS {
        return Err(DesignError::ResourceLimit);
    }
    let mut encoded = 0usize;
    let mut rgba = 0usize;
    for asset in assets.values() {
        encoded = encoded
            .checked_add(asset.png_bytes().len())
            .ok_or(DesignError::ResourceLimit)?;
        rgba = rgba
            .checked_add(asset.rgba_bytes().len())
            .ok_or(DesignError::ResourceLimit)?;
    }
    if encoded > raster::MAX_DOCUMENT_ENCODED || rgba > raster::MAX_DOCUMENT_RGBA {
        return Err(DesignError::ResourceLimit);
    }
    Ok(())
}

/// Decode a design archive, or open a single-document JSON/archive as Sheet 1.
pub fn decode_design(bytes: &[u8], fonts: &FontRegistry) -> Result<Design, DesignError> {
    if bytes.len() > project::MAX_PROJECT_BYTES {
        return Err(DesignError::ResourceLimit);
    }
    if bytes.starts_with(b"PK") {
        let (metadata, assets, outlines) = project::decode_container(bytes, "document.json")?;
        return decode_metadata(&metadata, &assets, &outlines, fonts);
    }
    decode_metadata(bytes, &HashMap::new(), &SavedOutlines::new(), fonts)
}

fn decode_metadata(
    metadata: &[u8],
    assets: &ContainerAssets,
    outlines: &SavedOutlines,
    fonts: &FontRegistry,
) -> Result<Design, DesignError> {
    if metadata.len() > MAX_FILE_BYTES {
        return Err(DesignError::ResourceLimit);
    }
    let probe: DesignProbe = serde_json::from_slice(metadata).map_err(|_| DesignError::Invalid)?;
    if probe.format.is_some() || probe.sheets.is_some() || probe.active_sheet_id.is_some() {
        return decode_new_metadata(metadata, probe, assets, outlines, fonts);
    }
    let mut document = Document::from_metadata_with_assets(metadata, fonts, assets, outlines)
        .map_err(|e| DesignError::Project(ProjectError::Document(e)))?;
    let name = document.name.take();
    let design = Design {
        format: DESIGN_FORMAT.to_owned(),
        version: DESIGN_VERSION,
        name,
        active_sheet_id: 1,
        sheets: vec![DesignSheet {
            id: 1,
            name: "Sheet 1".to_owned(),
            processing_defaults: document
                .material_contexts
                .first()
                .and_then(|context| context.defaults.clone())
                .unwrap_or_else(|| crate::material_context::VectorAssignment::defaults(0)),
            document,
        }],
    };
    let (_, used_assets) = design.validate_hydrated()?;
    validate_document_assets(&used_assets, assets)?;
    Ok(design)
}

fn decode_new_metadata(
    metadata: &[u8],
    probe: DesignProbe,
    assets: &ContainerAssets,
    outlines: &SavedOutlines,
    fonts: &FontRegistry,
) -> Result<Design, DesignError> {
    if probe.format.as_deref() != Some(DESIGN_FORMAT) {
        return Err(DesignError::UnsupportedFormat);
    }
    let version = probe
        .version
        .as_ref()
        .and_then(Value::as_u64)
        .ok_or(DesignError::Invalid)?;
    if version != u64::from(DESIGN_VERSION) {
        return Err(DesignError::UnsupportedVersion(version));
    }
    let wire: DesignMetadataOwned =
        serde_json::from_slice(metadata).map_err(|_| DesignError::Invalid)?;
    let mut sheets = Vec::with_capacity(wire.sheets.len());
    for sheet in wire.sheets {
        let raw = sheet.document.get().as_bytes();
        let document = Document::from_metadata_with_assets(raw, fonts, assets, outlines)
            .map_err(|e| DesignError::Project(ProjectError::Document(e)))?;
        if document.name.is_some() {
            return Err(DesignError::Invalid);
        }
        sheets.push(DesignSheet {
            id: sheet.id,
            name: sheet.name,
            processing_defaults: sheet.processing_defaults,
            document,
        });
    }
    let design = Design {
        format: wire.format,
        version: wire.version,
        name: wire.name,
        active_sheet_id: wire.active_sheet_id,
        sheets,
    };
    let (_, used_assets) = design.validate_hydrated()?;
    validate_document_assets(&used_assets, assets)?;
    Ok(design)
}

fn validate_document_assets(
    used: &ContainerAssets,
    archive_assets: &ContainerAssets,
) -> Result<(), DesignError> {
    if used.len() != archive_assets.len()
        || used.keys().any(|hash| !archive_assets.contains_key(hash))
    {
        return Err(DesignError::Invalid);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{material_context::MaterialContext, model::Document};

    fn design() -> Design {
        let mut body = Document::default();
        let mut lid = Document::default();
        attach_fixture_bitmap(&mut body);
        attach_fixture_bitmap(&mut lid);
        body.material_contexts
            .push(material_context(1, "Birch", 3.0));
        lid.material_contexts
            .push(material_context(2, "Acrylic", 3.0));
        let mut lid_defaults = crate::material_context::VectorAssignment::defaults(0);
        lid_defaults.score.settings.power_percent = 42.0;
        Design {
            format: DESIGN_FORMAT.to_owned(),
            version: DESIGN_VERSION,
            name: Some("Box project".to_owned()),
            active_sheet_id: 2,
            sheets: vec![
                DesignSheet {
                    id: 1,
                    name: "Body".to_owned(),
                    processing_defaults: crate::material_context::VectorAssignment::defaults(0),
                    document: body,
                },
                DesignSheet {
                    id: 2,
                    name: "Lid".to_owned(),
                    processing_defaults: lid_defaults,
                    document: lid,
                },
            ],
        }
    }

    fn material_context(id: i64, name: &str, thickness: f64) -> MaterialContext {
        MaterialContext {
            material: Some(crate::material_context::MaterialIdentity {
                id,
                name: name.to_owned(),
                category: "wood".to_owned(),
                catalogue_snapshot_sha256: "1".repeat(64),
                source_manifest_sha256: "2".repeat(64),
                source_detail_sha256: "3".repeat(64),
            }),
            effective_thickness_mm: thickness,
            defaults: Some(crate::material_context::VectorAssignment::defaults(0)),
            ..MaterialContext::default()
        }
    }

    fn attach_fixture_bitmap(document: &mut Document) {
        use crate::{curves::CurveTransform, model::Shape, raster::RasterAssetRef};
        document.shapes.push(Shape::Bitmap {
            id: 1,
            asset: RasterAssetRef::new(
                raster::decode_png(include_bytes!(
                    "../../../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"
                ))
                .unwrap(),
            ),
            transform: CurveTransform::default(),
            engrave: raster::EngraveSettings::default(),
        });
    }

    fn metadata(design: &Design) -> Vec<u8> {
        serialize_metadata(design, false).unwrap()
    }

    #[test]
    fn aggregate_roundtrips_sheet_order_material_context_and_navigation() {
        let design = design();
        let decoded =
            decode_design(&encode_design(&design).unwrap(), &FontRegistry::standard()).unwrap();
        assert_eq!(decoded, design);
        assert_eq!(decoded.sheets[1].processing_defaults.shape_id, 0);
        assert_eq!(
            decoded.sheets[1]
                .processing_defaults
                .score
                .settings
                .power_percent,
            42.0
        );
        assert_eq!(
            decoded.sheets[0].document.material_contexts[0]
                .material
                .as_ref()
                .unwrap()
                .name,
            "Birch"
        );
        assert_eq!(
            decoded.sheets[1].document.material_contexts[0]
                .material
                .as_ref()
                .unwrap()
                .name,
            "Acrylic"
        );
        let encoded = encode_design(&design).unwrap();
        let (_, archive_assets, _) = project::decode_container(&encoded, "document.json").unwrap();
        assert_eq!(archive_assets.len(), 1, "shared assets are stored once");
        let mut switched = design.clone();
        switched.active_sheet_id = 1;
        assert_eq!(
            design.dirty_metadata().unwrap(),
            switched.dirty_metadata().unwrap()
        );
        assert_ne!(metadata(&design), metadata(&switched));
    }

    #[test]
    fn blank_sheet_custom_material_and_processing_defaults_roundtrip() {
        let mut defaults = crate::material_context::VectorAssignment::defaults(0);
        defaults.score.settings.power_percent = 37.0;
        defaults.cut.settings.speed_mm_s = 22.0;
        let mut blank_document = Document::default();
        blank_document
            .material_contexts
            .push(material_context(9, "Basswood", 2.0));
        let blank = Design {
            format: DESIGN_FORMAT.to_owned(),
            version: DESIGN_VERSION,
            name: Some("Blank settings".to_owned()),
            active_sheet_id: 1,
            sheets: vec![DesignSheet {
                id: 1,
                name: "Empty sheet".to_owned(),
                processing_defaults: defaults,
                document: blank_document,
            }],
        };
        let reopened =
            decode_design(&encode_design(&blank).unwrap(), &FontRegistry::standard()).unwrap();
        assert!(reopened.sheets[0].document.shapes.is_empty());
        assert_eq!(
            reopened.sheets[0]
                .processing_defaults
                .score
                .settings
                .power_percent,
            37.0
        );
        assert_eq!(
            reopened.sheets[0]
                .processing_defaults
                .cut
                .settings
                .speed_mm_s,
            22.0
        );
        assert_eq!(
            reopened.sheets[0].document.material_contexts[0]
                .material
                .as_ref()
                .unwrap()
                .name,
            "Basswood"
        );
    }

    #[test]
    fn single_document_json_opens_as_one_sheet() {
        let document = Document {
            name: Some("Project".to_owned()),
            ..Document::default()
        };
        let design = decode_design(
            &document.metadata_json().unwrap(),
            &FontRegistry::standard(),
        )
        .unwrap();
        assert_eq!(design.name.as_deref(), Some("Project"));
        assert_eq!(design.active_sheet_id, 1);
        assert_eq!(design.sheets[0].name, "Sheet 1");
        assert_eq!(design.sheets[0].document.name, None);
        assert_eq!(
            design.sheets[0].document,
            Document {
                name: None,
                ..document
            }
        );
    }

    #[test]
    fn single_document_zip_opens_as_one_sheet() {
        let mut single_document = Document {
            name: Some("Raster project".to_owned()),
            ..Document::default()
        };
        attach_fixture_bitmap(&mut single_document);
        let archive = project::encode_project(&single_document).unwrap();
        assert!(archive.starts_with(b"PK"));
        let design = decode_design(&archive, &FontRegistry::standard()).unwrap();
        assert_eq!(design.sheets.len(), 1);
        assert_eq!(design.sheets[0].name, "Sheet 1");
        assert_eq!(design.name.as_deref(), Some("Raster project"));
        assert_eq!(design.sheets[0].document.shapes.len(), 1);
    }

    #[test]
    fn invalid_sheet_structure_is_rejected() {
        let valid = design();
        let cases = [
            Design {
                sheets: vec![],
                ..valid.clone()
            },
            Design {
                sheets: vec![valid.sheets[0].clone(), valid.sheets[0].clone()],
                ..valid.clone()
            },
            Design {
                active_sheet_id: 0,
                ..valid.clone()
            },
            Design {
                sheets: vec![DesignSheet {
                    id: 0,
                    ..valid.sheets[0].clone()
                }],
                active_sheet_id: 0,
                ..valid.clone()
            },
            Design {
                sheets: vec![DesignSheet {
                    name: "  ".to_owned(),
                    ..valid.sheets[0].clone()
                }],
                active_sheet_id: 1,
                ..valid.clone()
            },
            Design {
                sheets: vec![DesignSheet {
                    processing_defaults: crate::material_context::VectorAssignment::defaults(7),
                    ..valid.sheets[0].clone()
                }],
                active_sheet_id: 1,
                ..valid.clone()
            },
            Design {
                sheets: (0..=MAX_SHEETS)
                    .map(|i| DesignSheet {
                        id: i as u64 + 1,
                        name: format!("Sheet {i}"),
                        processing_defaults: crate::material_context::VectorAssignment::defaults(0),
                        document: Document::default(),
                    })
                    .collect(),
                active_sheet_id: 1,
                ..valid.clone()
            },
        ];
        for invalid in cases {
            assert!(invalid.validate().is_err());
            assert!(encode_design(&invalid).is_err());
        }
    }

    #[test]
    fn aggregate_discriminator_and_version_fail_without_single_document_fallback() {
        let mut value: Value = serde_json::from_slice(&metadata(&design())).unwrap();
        value["format"] = Value::String("other-format".to_owned());
        assert_eq!(
            decode_design(
                &serde_json::to_vec(&value).unwrap(),
                &FontRegistry::standard()
            ),
            Err(DesignError::UnsupportedFormat)
        );
        value["format"] = Value::String(DESIGN_FORMAT.to_owned());
        value["version"] = Value::from(99);
        assert_eq!(
            decode_design(
                &serde_json::to_vec(&value).unwrap(),
                &FontRegistry::standard()
            ),
            Err(DesignError::UnsupportedVersion(99))
        );
    }

    #[test]
    fn dirty_metadata_tracks_name_sheet_names_order_and_content_but_not_active_sheet() {
        let original = design();
        let mut changed = original.clone();
        changed.active_sheet_id = 1;
        assert_eq!(
            original.dirty_metadata().unwrap(),
            changed.dirty_metadata().unwrap()
        );
        changed.sheets.swap(0, 1);
        assert_ne!(
            original.dirty_metadata().unwrap(),
            changed.dirty_metadata().unwrap()
        );
        changed = original.clone();
        changed.name = Some("Renamed".to_owned());
        assert_ne!(
            original.dirty_metadata().unwrap(),
            changed.dirty_metadata().unwrap()
        );
        changed = original.clone();
        changed.sheets[0].name = "Renamed body".to_owned();
        assert_ne!(
            original.dirty_metadata().unwrap(),
            changed.dirty_metadata().unwrap()
        );
        changed = original.clone();
        changed.sheets[0].document.material_contexts[0].effective_thickness_mm = 4.0;
        assert_ne!(
            original.dirty_metadata().unwrap(),
            changed.dirty_metadata().unwrap()
        );
    }

    #[test]
    fn aggregate_metadata_limit_applies_to_all_sheets_together() {
        use crate::model::Shape;
        // Full sheets that each fit, but not all together.
        let mut document = Document::default();
        for shape_id in 1..=crate::model::MAX_SHAPES as u64 {
            document.shapes.push(Shape::Rectangle {
                id: shape_id,
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                x: 10.0,
                y: 10.0,
                width: 20.0,
                height: 20.0,
            });
            document
                .processing_settings
                .push(crate::material_context::VectorAssignment::defaults(
                    shape_id,
                ));
        }
        let size = serde_json::to_vec(&document).unwrap().len();
        let sheets = (1..=(MAX_FILE_BYTES / size + 1) as u64)
            .map(|id| DesignSheet {
                id,
                name: format!("Sheet {id}"),
                processing_defaults: crate::material_context::VectorAssignment::defaults(0),
                document: document.clone(),
            })
            .collect::<Vec<_>>();
        assert!(sheets.len() <= MAX_SHEETS);
        let aggregate = Design {
            format: DESIGN_FORMAT.to_owned(),
            version: DESIGN_VERSION,
            name: None,
            active_sheet_id: 1,
            sheets,
        };
        let result = encode_design(&aggregate);
        assert!(
            matches!(result, Err(DesignError::ResourceLimit)),
            "unexpected aggregate metadata result: {result:?}"
        );
        assert_eq!(aggregate.validate(), Err(DesignError::ResourceLimit));
        assert_eq!(aggregate.dirty_metadata(), Err(DesignError::ResourceLimit));
    }

    #[test]
    fn unused_archive_assets_are_rejected() {
        let archive = encode_design(&design()).unwrap();
        let (metadata, mut assets, outlines) =
            project::decode_container(&archive, "document.json").unwrap();
        let extra = raster::decode_png(include_bytes!(
            "../../../tests/fixtures/specs/draft/fixtures/JOB-018/input.png"
        ))
        .unwrap();
        assets.insert(extra.info().sha256.clone(), extra);
        let archive =
            project::encode_container("document.json", &metadata, &assets, &outlines).unwrap();
        assert!(matches!(
            decode_design(&archive, &FontRegistry::standard()),
            Err(DesignError::Invalid)
        ));
    }

    #[test]
    fn aggregate_asset_budget_is_not_multiplied_by_sheet_count() {
        use crate::{curves::CurveTransform, model::Shape, raster::RasterAssetRef};
        let mut documents = [Document::default(), Document::default()];
        for index in 0..66u8 {
            let mut png_bytes = Vec::new();
            {
                let mut encoder = png::Encoder::new(&mut png_bytes, 1, 1);
                encoder.set_color(png::ColorType::Rgb);
                encoder.set_depth(png::BitDepth::Eight);
                encoder
                    .write_header()
                    .unwrap()
                    .write_image_data(&[index, index.wrapping_add(1), 80])
                    .unwrap();
            }
            let sheet_index = usize::from(index >= 33);
            let id = documents[sheet_index].shapes.len() as u64 + 1;
            documents[sheet_index].shapes.push(Shape::Bitmap {
                id,
                asset: RasterAssetRef::new(raster::decode_png(&png_bytes).unwrap()),
                transform: CurveTransform::default(),
                engrave: raster::EngraveSettings::default(),
            });
        }
        let design = Design {
            format: DESIGN_FORMAT.to_owned(),
            version: DESIGN_VERSION,
            name: None,
            active_sheet_id: 1,
            sheets: documents
                .into_iter()
                .enumerate()
                .map(|(index, document)| DesignSheet {
                    id: index as u64 + 1,
                    name: format!("Sheet {index}"),
                    processing_defaults: crate::material_context::VectorAssignment::defaults(0),
                    document,
                })
                .collect(),
        };
        assert_eq!(design.validate(), Err(DesignError::ResourceLimit));
        assert!(matches!(
            encode_design(&design),
            Err(DesignError::ResourceLimit)
        ));
    }

    #[test]
    fn project_byte_limit_applies_to_design_input() {
        let oversized = vec![0; project::MAX_PROJECT_BYTES + 1];
        assert_eq!(
            decode_design(&oversized, &FontRegistry::standard()),
            Err(DesignError::ResourceLimit)
        );
    }

    #[test]
    fn malformed_envelopes_are_not_single_documents() {
        let malformed = br#"{"format":"lasercraft-design","version":1,"name":null,"active_sheet_id":1,"sheets":[],"extra":true}"#;
        assert!(decode_design(malformed, &FontRegistry::standard()).is_err());
        let missing_version =
            br#"{"format":"lasercraft-design","name":null,"active_sheet_id":1,"sheets":[]}"#;
        assert!(decode_design(missing_version, &FontRegistry::standard()).is_err());
    }
}
