//! Pure resolution of ordinary offline Process inputs into an explicit planar context.
//!
//! This has no session, placement observation, transport or upload authority. A future
//! Session entrypoint must bind the returned provenance and context to its guarded candidate.

use crate::accessory_policy::ProcessAccessoryPolicy;
use crate::device_error::DeviceError::{self, Refused};
use crate::job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile};
use crate::score::{PlanarTranslation, TranslationProvenance};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProcessMaterialSelection {
    /// The source's absent/falsy material-detail branch, not an actual Plastic workpiece.
    UnknownWithoutDetail {},
    ExplicitCategory {
        category: MaterialCategory,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProcessPlacementSelection {
    /// Characterized neutral M1 Ultra 20 W disconnected setup only.
    PinnedM1Ultra20WOfflineDefault {},
    ExplicitOffline {
        translation: PlanarTranslation,
    },
    DocumentCoordinates {},
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessPreparationInput {
    pub profile: PlanarSetupProfile,
    pub material: ProcessMaterialSelection,
    pub placement: ProcessPlacementSelection,
    pub manual_distance_mm: f64,
}

/// A routing heuristic only, never an emitted relocation or device-position
/// authority. Live observations require a separate qualified acquisition path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RoutingStartSelection {
    /// Explicit offline routing heuristic in emitted/output micrometres; not an emitted move or
    /// live position authority. Required for Auto. Observed-head starts are unsupported.
    OfflineEmitted {
        #[schemars(range(min = -1_000_000_000, max = 1_000_000_000))]
        x_um: i64,
        #[schemars(range(min = -1_000_000_000, max = 1_000_000_000))]
        y_um: i64,
    },
    /// Unsupported; omitted from published schemas.
    #[schemars(skip)]
    ObservedHead {},
}
impl RoutingStartSelection {
    pub(crate) fn qualify(
        self,
    ) -> Result<crate::automatic_vector_ordering::GridPoint, ProcessPreparationError> {
        match self {
            Self::OfflineEmitted { x_um, y_um } => {
                let bound = crate::automatic_vector_ordering::MAX_COORDINATE_UM;
                if !(-bound..=bound).contains(&x_um) || !(-bound..=bound).contains(&y_um) {
                    return Err(ProcessPreparationError::InvalidRoutingStart);
                }
                Ok(crate::automatic_vector_ordering::GridPoint { x_um, y_um })
            }
            Self::ObservedHead {} => Err(ProcessPreparationError::ObservedRoutingStartUnsupported),
        }
    }
}

/// Transient document-scoped selection. Distance remains in the shared preparation reducer.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "SelectionWire")]
pub struct OrdinaryProcessSelection {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routing_start: Option<RoutingStartSelection>,
    pub accessory_policy: ProcessAccessoryPolicy,
    pub material: ProcessMaterialSelection,
    pub placement: ProcessPlacementSelection,
}

impl OrdinaryProcessSelection {
    pub fn resolve(
        self,
        document: &crate::model::Document,
        manual_distance_mm: f64,
    ) -> Result<ResolvedProcessPreparation, ProcessPreparationError> {
        self.qualify_routing_start(document.processing_ordering)?;
        let profile = self
            .accessory_policy
            .resolve(document)
            .map_err(|_| ProcessPreparationError::InvalidProfile)?;
        resolve_document_preparation(
            document,
            ProcessPreparationInput {
                profile,
                material: self.material,
                placement: self.placement,
                manual_distance_mm,
            },
        )
    }

    pub(crate) fn qualify_routing_start(
        self,
        ordering: crate::model::ProcessingDocumentOrdering,
    ) -> Result<Option<crate::automatic_vector_ordering::GridPoint>, ProcessPreparationError> {
        let start = self
            .routing_start
            .map(RoutingStartSelection::qualify)
            .transpose()?;
        if ordering == crate::model::ProcessingDocumentOrdering::AutoContainedNearby
            && start.is_none()
        {
            return Err(ProcessPreparationError::RoutingStartRequired);
        }
        Ok(start)
    }

    /// Structural admission only. Recommended values are resolved again against
    /// the guarded current document; this never supplies a candidate context.
    pub fn validate(self, manual_distance_mm: f64) -> Result<(), ProcessPreparationError> {
        self.resolve(&crate::model::Document::default(), manual_distance_mm)
            .map(|_| ())
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
enum SelectionWire {
    Current(CurrentSelectionWire),
    Profile(ProfileSelectionWire),
}
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct CurrentSelectionWire {
    #[serde(default)]
    routing_start: Option<RoutingStartSelection>,
    accessory_policy: ProcessAccessoryPolicy,
    material: ProcessMaterialSelection,
    placement: ProcessPlacementSelection,
}
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ProfileSelectionWire {
    profile: PlanarSetupProfile,
    material: ProcessMaterialSelection,
    placement: ProcessPlacementSelection,
}
impl TryFrom<SelectionWire> for OrdinaryProcessSelection {
    type Error = &'static str;
    fn try_from(value: SelectionWire) -> Result<Self, Self::Error> {
        Ok(match value {
            SelectionWire::Current(value) => Self {
                routing_start: value.routing_start,
                accessory_policy: value.accessory_policy,
                material: value.material,
                placement: value.placement,
            },
            SelectionWire::Profile(value) => Self {
                routing_start: None,
                accessory_policy: match value.profile {
                    PlanarSetupProfile::M1Ultra20WNeutralOffline => {
                        ProcessAccessoryPolicy::NeutralOffline
                    }
                    PlanarSetupProfile::M1Ultra20WExplicitPlanar(value) => {
                        ProcessAccessoryPolicy::Explicit(value)
                    }
                },
                material: value.material,
                placement: value.placement,
            },
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MaterialResolutionProvenance {
    AbsentMaterialDetailPlasticBranch,
    ExplicitWood,
    ExplicitPlastic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlacementResolutionProvenance {
    PinnedM1Ultra20WOfflineDefault,
    ExplicitOfflineTranslation,
    DocumentCoordinates,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreparationAuthority {
    OfflineOnly,
    RetainedCalibration,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedProcessPreparation {
    pub output_scope: crate::output::OutputScope,
    pub context: PlanarJobContext,
    pub material_provenance: MaterialResolutionProvenance,
    pub placement_provenance: PlacementResolutionProvenance,
    pub authority: PreparationAuthority,
}

/// Immutable successful settings read used by a connected ordinary candidate.
/// A replacement read (even identical values), pending/failing read or reconnect
/// retires this binding. This is requested configuration, not physical airflow.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ObservedHeadAirBinding {
    pub connection_epoch: u64,
    pub settings_attempt_id: u64,
    pub observation: crate::device::DeviceSettingsObservation,
    pub requested: crate::job::HeadAirAssist,
    /// The laser reports Studio's V2 air pump (`airassistV2_app`).
    pub air_pump_v2: bool,
}

impl ObservedHeadAirBinding {
    pub fn from_snapshot(
        snapshot: &crate::device::DeviceSettingsSnapshot,
        connection_epoch: u64,
    ) -> Result<Self, DeviceError> {
        use crate::accessory_settings::{AirAssistState, Observed};
        use crate::job::{HeadAirAssist, HeadAirAssistLevels};
        if !snapshot.configured
            || snapshot.connection_epoch != connection_epoch
            || snapshot.state != crate::device::IdentityState::Succeeded
            || snapshot.last_error.is_some()
        {
            return Err(Refused("process_air_unavailable"));
        }
        let observation = snapshot
            .last_success
            .as_ref()
            .ok_or(Refused("process_air_unavailable"))?;
        let accessories = observation
            .accessories
            .as_ref()
            .ok_or(Refused("process_air_unavailable"))?;
        let air_pump_v2 = accessories
            .v2_source_predicate
            .ok_or(Refused("process_air_unavailable"))?;
        let requested = match accessories.state {
            Observed::Value(AirAssistState::Off) => HeadAirAssist::Off,
            Observed::Value(AirAssistState::On) => match (
                &observation.settings.airassist_cut,
                &observation.settings.airassist_grave,
            ) {
                (Observed::Value(cut), Observed::Value(score)) if *cut <= 4 && *score <= 4 => {
                    HeadAirAssist::Levels(HeadAirAssistLevels {
                        cut: *cut,
                        score: *score,
                    })
                }
                _ => return Err(Refused("process_air_unavailable")),
            },
            _ => return Err(Refused("process_air_unavailable")),
        };
        Ok(Self {
            connection_epoch,
            settings_attempt_id: snapshot
                .attempt_id
                .ok_or(Refused("process_air_unavailable"))?,
            observation: observation.clone(),
            requested,
            air_pump_v2,
        })
    }

    pub fn is_current(&self, snapshot: &crate::device::DeviceSettingsSnapshot) -> bool {
        Self::from_snapshot(snapshot, self.connection_epoch).as_ref() == Ok(self)
    }

    pub fn apply(
        &self,
        resolved: &mut ResolvedProcessPreparation,
    ) -> Result<(), ProcessPreparationError> {
        let mut accessories = resolved
            .context
            .profile
            .resolved_accessories()
            .map_err(|_| ProcessPreparationError::InvalidProfile)?;
        accessories.head_air_assist = self.requested;
        accessories.air_pump_v2 = self.air_pump_v2;
        resolved.context.profile = PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessPreparationError {
    RoutingStartRequired,
    InvalidRoutingStart,
    ObservedRoutingStartUnsupported,
    InvalidDistance,
    InvalidProfile,
    IncompatiblePinnedPreset,
    InvalidTranslation,
    UnsupportedMaterialCategory,
}

impl ProcessPreparationError {
    pub fn code(self) -> &'static str {
        match self {
            Self::UnsupportedMaterialCategory => "unsupported_material_category",
            Self::RoutingStartRequired => "automatic_routing_start_required",
            Self::InvalidRoutingStart => "invalid_routing_start",
            Self::ObservedRoutingStartUnsupported => "observed_routing_start_unsupported",
            _ => "invalid_process_context",
        }
    }
}

/// Resolve only the named ordinary offline preparation branch. This preserves explicit
/// translation zero and does not change the underlying compiler's defaults or deduction.
pub fn resolve_process_preparation(
    input: ProcessPreparationInput,
) -> Result<ResolvedProcessPreparation, ProcessPreparationError> {
    if !input.manual_distance_mm.is_finite() || !(0.0..=33.0).contains(&input.manual_distance_mm) {
        return Err(ProcessPreparationError::InvalidDistance);
    }
    input
        .profile
        .resolved_accessories()
        .map_err(|_| ProcessPreparationError::InvalidProfile)?;
    let (material_category, material_provenance) = match input.material {
        ProcessMaterialSelection::UnknownWithoutDetail {} => (
            MaterialCategory::Plastic,
            MaterialResolutionProvenance::AbsentMaterialDetailPlasticBranch,
        ),
        ProcessMaterialSelection::ExplicitCategory {
            category: MaterialCategory::Wood,
        } => (
            MaterialCategory::Wood,
            MaterialResolutionProvenance::ExplicitWood,
        ),
        ProcessMaterialSelection::ExplicitCategory {
            category: MaterialCategory::Plastic,
        } => (
            MaterialCategory::Plastic,
            MaterialResolutionProvenance::ExplicitPlastic,
        ),
    };
    let (translation, placement_provenance) = match input.placement {
        ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {} => {
            if input.profile != PlanarSetupProfile::M1Ultra20WNeutralOffline {
                return Err(ProcessPreparationError::IncompatiblePinnedPreset);
            }
            (
                PlanarTranslation::explicit_offline(29.0, 0.0),
                PlacementResolutionProvenance::PinnedM1Ultra20WOfflineDefault,
            )
        }
        ProcessPlacementSelection::ExplicitOffline { translation } => {
            if translation.provenance != TranslationProvenance::ExplicitOfflineTranslation
                || !translation.x_offset_mm.is_finite()
                || !translation.y_offset_mm.is_finite()
            {
                return Err(ProcessPreparationError::InvalidTranslation);
            }
            (
                translation,
                PlacementResolutionProvenance::ExplicitOfflineTranslation,
            )
        }
        ProcessPlacementSelection::DocumentCoordinates {} => (
            PlanarTranslation::document_coordinates(),
            PlacementResolutionProvenance::DocumentCoordinates,
        ),
    };
    Ok(ResolvedProcessPreparation {
        output_scope: input.profile.output_scope(),
        context: PlanarJobContext {
            profile: input.profile,
            material_category,
            translation,
            manual_distance_mm: Some(input.manual_distance_mm),
        },
        material_provenance,
        placement_provenance,
        authority: PreparationAuthority::OfflineOnly,
    })
}

/// Retained canvas Material is authoritative when present; legacy transient
/// material selection remains applicable only before a canvas context exists.
pub fn resolve_document_preparation(
    document: &crate::model::Document,
    mut input: ProcessPreparationInput,
) -> Result<ResolvedProcessPreparation, ProcessPreparationError> {
    if let Some(context) = document.material_contexts.first() {
        input.material = match context.material.as_ref().map(|m| m.category.as_str()) {
            Some("Wood") => ProcessMaterialSelection::ExplicitCategory {
                category: MaterialCategory::Wood,
            },
            Some("Plastic") => ProcessMaterialSelection::ExplicitCategory {
                category: MaterialCategory::Plastic,
            },
            None => ProcessMaterialSelection::UnknownWithoutDetail {},
            Some(_) => return Err(ProcessPreparationError::UnsupportedMaterialCategory),
        };
    }
    resolve_process_preparation(input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{job::PlanarAccessories, model::Document};

    fn input() -> ProcessPreparationInput {
        ProcessPreparationInput {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material: ProcessMaterialSelection::UnknownWithoutDetail {},
            placement: ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {},
            manual_distance_mm: 10.0,
        }
    }

    #[test]
    fn absent_detail_and_explicit_plastic_share_context_but_not_provenance() {
        let unknown = resolve_process_preparation(input()).unwrap();
        assert_eq!(unknown.context.material_category, MaterialCategory::Plastic);
        assert_eq!(unknown.context.translation.x_offset_mm, 29.0);
        assert_eq!(unknown.context.translation.y_offset_mm, 0.0);
        assert_eq!(unknown.authority, PreparationAuthority::OfflineOnly);
        let explicit = resolve_process_preparation(ProcessPreparationInput {
            material: ProcessMaterialSelection::ExplicitCategory {
                category: MaterialCategory::Plastic,
            },
            ..input()
        })
        .unwrap();
        assert_eq!(unknown.context, explicit.context);
        assert_ne!(unknown.material_provenance, explicit.material_provenance);
        let wood = resolve_process_preparation(ProcessPreparationInput {
            material: ProcessMaterialSelection::ExplicitCategory {
                category: MaterialCategory::Wood,
            },
            ..input()
        })
        .unwrap();
        assert_eq!(wood.context.material_category, MaterialCategory::Wood);
        assert_eq!(
            wood.material_provenance,
            MaterialResolutionProvenance::ExplicitWood
        );
    }

    #[test]
    fn explicit_zero_is_distinct_from_document_coordinates_and_preset() {
        let explicit = resolve_process_preparation(ProcessPreparationInput {
            placement: ProcessPlacementSelection::ExplicitOffline {
                translation: PlanarTranslation::explicit_offline(0.0, 0.0),
            },
            ..input()
        })
        .unwrap();
        let document = resolve_process_preparation(ProcessPreparationInput {
            placement: ProcessPlacementSelection::DocumentCoordinates {},
            ..input()
        })
        .unwrap();
        assert_ne!(
            explicit.context.translation.provenance,
            document.context.translation.provenance
        );
        assert_eq!(explicit.context.translation.x_offset_mm, 0.0);
        assert_eq!(document.context.translation.x_offset_mm, 0.0);
        assert_ne!(explicit.placement_provenance, document.placement_provenance);
    }

    #[test]
    fn rejects_invalid_distance_and_translation() {
        for value in [f64::NAN, f64::INFINITY, -0.1, 33.1] {
            assert_eq!(
                resolve_process_preparation(ProcessPreparationInput {
                    manual_distance_mm: value,
                    ..input()
                }),
                Err(ProcessPreparationError::InvalidDistance)
            );
        }
        assert_eq!(
            resolve_process_preparation(ProcessPreparationInput {
                placement: ProcessPlacementSelection::ExplicitOffline {
                    translation: PlanarTranslation::document_coordinates(),
                },
                ..input()
            }),
            Err(ProcessPreparationError::InvalidTranslation)
        );
        assert_eq!(
            resolve_process_preparation(ProcessPreparationInput {
                placement: ProcessPlacementSelection::ExplicitOffline {
                    translation: PlanarTranslation::explicit_offline(f64::INFINITY, 0.0),
                },
                ..input()
            }),
            Err(ProcessPreparationError::InvalidTranslation)
        );
    }

    #[test]
    fn pinned_preset_requires_neutral_profile_and_accessories_are_validated() {
        assert_eq!(
            resolve_process_preparation(ProcessPreparationInput {
                profile: PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories::neutral()),
                ..input()
            }),
            Err(ProcessPreparationError::IncompatiblePinnedPreset)
        );
        let mut invalid = PlanarAccessories::neutral();
        invalid.backpack = 0;
        assert_eq!(
            resolve_process_preparation(ProcessPreparationInput {
                profile: PlanarSetupProfile::M1Ultra20WExplicitPlanar(invalid),
                placement: ProcessPlacementSelection::DocumentCoordinates {},
                ..input()
            }),
            Err(ProcessPreparationError::InvalidProfile)
        );
    }
    #[test]
    fn ordinary_selection_wire_has_strict_policy_or_legacy_profile() {
        let selection = OrdinaryProcessSelection {
            routing_start: None,
            accessory_policy: ProcessAccessoryPolicy::SourceRecommended,
            material: ProcessMaterialSelection::UnknownWithoutDetail {},
            placement: ProcessPlacementSelection::DocumentCoordinates {},
        };
        let value = serde_json::to_value(selection).unwrap();
        assert_eq!(
            serde_json::from_value::<OrdinaryProcessSelection>(value.clone()).unwrap(),
            selection
        );
        for profile in [
            PlanarSetupProfile::M1Ultra20WNeutralOffline,
            PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories::neutral()),
        ] {
            let mut legacy = value.clone();
            legacy.as_object_mut().unwrap().remove("accessory_policy");
            legacy["profile"] = serde_json::to_value(profile).unwrap();
            let decoded: OrdinaryProcessSelection = serde_json::from_value(legacy).unwrap();
            assert_eq!(
                decoded
                    .accessory_policy
                    .resolve(&Document::default())
                    .unwrap(),
                profile
            );
            let mut conflict = value.clone();
            conflict["profile"] = serde_json::to_value(profile).unwrap();
            assert!(serde_json::from_value::<OrdinaryProcessSelection>(conflict).is_err());
        }
        let mut extra = value.clone();
        extra["unknown"] = serde_json::json!(true);
        assert!(serde_json::from_value::<OrdinaryProcessSelection>(extra).is_err());
        let mut null = value;
        null["accessory_policy"] = serde_json::Value::Null;
        assert!(serde_json::from_value::<OrdinaryProcessSelection>(null).is_err());
    }

    #[test]
    fn recommended_selection_resolves_current_material_and_never_inherits_pinned_offset() {
        let mut document = Document::from_json(include_bytes!(
            "../tests/fixtures/documents/birch-transfer.json"
        ))
        .unwrap();
        let selected = OrdinaryProcessSelection {
            routing_start: None,
            accessory_policy: ProcessAccessoryPolicy::SourceRecommended,
            material: ProcessMaterialSelection::UnknownWithoutDetail {},
            placement: ProcessPlacementSelection::DocumentCoordinates {},
        };
        let birch = PlanarAccessories {
            backpack: 100,
            purifier: 4,
            ..PlanarAccessories::neutral()
        };
        assert_eq!(
            selected.resolve(&document, 10.).unwrap().context.profile,
            PlanarSetupProfile::M1Ultra20WExplicitPlanar(birch)
        );
        document.material_contexts[0].material = None;
        document.material_contexts[0].defaults = None;
        assert_eq!(
            selected.resolve(&document, 10.).unwrap().context.profile,
            PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories {
                purifier: 4,
                ..PlanarAccessories::neutral()
            })
        );
        let explicit = OrdinaryProcessSelection {
            routing_start: None,
            accessory_policy: ProcessAccessoryPolicy::Explicit(birch),
            ..selected
        };
        assert_eq!(
            explicit.resolve(&document, 10.).unwrap().context.profile,
            PlanarSetupProfile::M1Ultra20WExplicitPlanar(birch)
        );
        let pinned = OrdinaryProcessSelection {
            placement: ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {},
            ..selected
        };
        assert_eq!(
            pinned.resolve(&document, 10.),
            Err(ProcessPreparationError::IncompatiblePinnedPreset)
        );
    }
}
