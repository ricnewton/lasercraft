//! The owner's own processing recipes and starred recipes. This is application
//! data, kept beside the material catalogue and never in a project file.
use crate::material_context::{FillSettings, VectorOperation};
use crate::model::ProcessSettings;
use crate::raster::EngraveSettings;
use serde::{Deserialize, Serialize};

/// Stored format version. Other versions are refused, never migrated.
pub const LIBRARY_VERSION: u32 = 1;
pub const MAX_RECIPES: usize = 500;
pub const MAX_FAVOURITES: usize = 1000;
const MAX_LABEL_CHARS: usize = 80;
const MAX_NOTES_CHARS: usize = 2000;
const MAX_THICKNESS_MM: f64 = 100.;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RecipeError {
    #[error("{0}")]
    Invalid(String),
    #[error("No saved recipe has ID {0}")]
    NotFound(u64),
    #[error("{0}")]
    Limit(String),
    /// The application library could not be read or written.
    #[error("Saved recipes are unavailable: {0}")]
    Storage(String),
}
impl crate::ErrorCode for RecipeError {
    fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "invalid_arguments",
            Self::NotFound(_) => "recipe_not_found",
            Self::Limit(_) => "resource_limit",
            Self::Storage(_) => "storage_error",
        }
    }
}
fn invalid(message: impl Into<String>) -> RecipeError {
    RecipeError::Invalid(message.into())
}

/// One object's processing settings: a vector operation or an image engrave.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "operation", content = "settings", rename_all = "snake_case")]
pub enum RecipeSettings {
    Score(ProcessSettings),
    /// Engrave (fill) of vector artwork.
    Fill(FillSettings),
    Cut(ProcessSettings),
    /// Engrave of an image.
    Bitmap(EngraveSettings),
}
impl RecipeSettings {
    pub fn validate(&self) -> Result<(), RecipeError> {
        match self {
            Self::Score(s) if !s.cut_options.outline_off() => {
                Err(invalid("Kerf offset, overcut and tabs apply to Cut only"))
            }
            Self::Score(s) | Self::Cut(s) => s.validate().map_err(|e| invalid(e.to_string())),
            Self::Fill(s) => s.validate().map_err(|e| invalid(e.to_string())),
            Self::Bitmap(s) => s.validate().map_err(|e| invalid(e.to_string())),
        }
    }
    /// The vector operation, or `None` for an image recipe.
    pub fn vector_operation(&self) -> Option<VectorOperation> {
        match self {
            Self::Score(_) => Some(VectorOperation::Score),
            Self::Fill(_) => Some(VectorOperation::Fill),
            Self::Cut(_) => Some(VectorOperation::Cut),
            Self::Bitmap(_) => None,
        }
    }
}

/// What the owner types about a recipe.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeDetails {
    /// Recipe name, 1–80 characters.
    #[schemars(length(min = 1, max = 80))]
    pub name: String,
    /// Material the recipe is for, such as "Birch plywood"; 1–80 characters.
    #[schemars(length(min = 1, max = 80))]
    pub material: String,
    /// Material thickness in millimetres, when it matters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("exclusiveMinimum" = 0), range(max = 100))]
    pub thickness_mm: Option<f64>,
    /// Free notes, up to 2000 characters.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[schemars(length(max = 2000))]
    pub notes: String,
}
fn label(text: &str, what: &str) -> Result<(), RecipeError> {
    let count = text.chars().count();
    if text.trim().is_empty() || count > MAX_LABEL_CHARS || text.chars().any(char::is_control) {
        return Err(invalid(format!(
            "{what} must be 1 to {MAX_LABEL_CHARS} characters on one line"
        )));
    }
    Ok(())
}
impl RecipeDetails {
    /// Trim the typed text; an empty thickness or notes means none.
    pub fn normalized(mut self) -> Result<Self, RecipeError> {
        self.name = self.name.trim().to_owned();
        self.material = self.material.trim().to_owned();
        self.notes = self.notes.trim().to_owned();
        self.validate()?;
        Ok(self)
    }
    fn validate(&self) -> Result<(), RecipeError> {
        label(&self.name, "Name")?;
        label(&self.material, "Material")?;
        if self
            .thickness_mm
            .is_some_and(|t| !t.is_finite() || t <= 0. || t > MAX_THICKNESS_MM)
        {
            return Err(invalid(format!(
                "Thickness must be more than 0 and at most {MAX_THICKNESS_MM} mm"
            )));
        }
        if self.notes.chars().count() > MAX_NOTES_CHARS
            || self
                .notes
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
        {
            return Err(invalid(format!(
                "Notes must be at most {MAX_NOTES_CHARS} characters of text"
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserRecipe {
    pub id: u64,
    pub details: RecipeDetails,
    pub process: RecipeSettings,
}

/// A starred recipe: one of the owner's, or one catalogue recipe variant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RecipeRef {
    User {
        #[schemars(range(min = 1))]
        id: u64,
    },
    Catalogue {
        #[schemars(range(min = 0))]
        material_id: i64,
        #[schemars(range(min = 0))]
        variant_id: i64,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeLibrary {
    version: u32,
    next_id: u64,
    recipes: Vec<UserRecipe>,
    favourites: Vec<RecipeRef>,
}
impl Default for RecipeLibrary {
    fn default() -> Self {
        Self {
            version: LIBRARY_VERSION,
            next_id: 1,
            recipes: Vec::new(),
            favourites: Vec::new(),
        }
    }
}

impl RecipeLibrary {
    pub fn decode(bytes: &[u8]) -> Result<Self, RecipeError> {
        let library: Self = serde_json::from_slice(bytes).map_err(|e| invalid(e.to_string()))?;
        library.validate()?;
        Ok(library)
    }
    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("recipe library serializes")
    }
    fn validate(&self) -> Result<(), RecipeError> {
        if self.version != LIBRARY_VERSION {
            return Err(invalid("Unsupported saved recipe format"));
        }
        if self.recipes.len() > MAX_RECIPES || self.favourites.len() > MAX_FAVOURITES {
            return Err(invalid("Saved recipes exceed their limits"));
        }
        let mut ids = std::collections::HashSet::new();
        for recipe in &self.recipes {
            if recipe.id == 0 || recipe.id >= self.next_id || !ids.insert(recipe.id) {
                return Err(invalid("Saved recipe IDs are invalid"));
            }
            recipe.details.validate()?;
            recipe.process.validate()?;
        }
        for (index, favourite) in self.favourites.iter().enumerate() {
            let valid = match favourite {
                RecipeRef::User { id } => ids.contains(id),
                RecipeRef::Catalogue {
                    material_id,
                    variant_id,
                } => *material_id >= 0 && *variant_id >= 0,
            };
            if !valid || self.favourites[..index].contains(favourite) {
                return Err(invalid("Favourite recipes are invalid"));
            }
        }
        Ok(())
    }
    pub fn recipe(&self, id: u64) -> Result<&UserRecipe, RecipeError> {
        self.recipes
            .iter()
            .find(|r| r.id == id)
            .ok_or(RecipeError::NotFound(id))
    }
    pub fn favourites(&self) -> &[RecipeRef] {
        &self.favourites
    }
    pub fn is_favourite(&self, recipe: &RecipeRef) -> bool {
        self.favourites.contains(recipe)
    }
    /// The owner's recipes, favourites first, then by material and name.
    pub fn listed(&self, favourites_only: bool) -> Vec<&UserRecipe> {
        let favourite = |r: &UserRecipe| self.is_favourite(&RecipeRef::User { id: r.id });
        let mut listed: Vec<_> = self
            .recipes
            .iter()
            .filter(|r| !favourites_only || favourite(r))
            .collect();
        listed.sort_by_cached_key(|r| {
            (
                !favourite(r),
                r.details.material.to_lowercase(),
                r.details.name.to_lowercase(),
                r.id,
            )
        });
        listed
    }
    pub fn add(
        &mut self,
        details: RecipeDetails,
        process: RecipeSettings,
    ) -> Result<u64, RecipeError> {
        let details = details.normalized()?;
        process.validate()?;
        if self.recipes.len() >= MAX_RECIPES {
            return Err(RecipeError::Limit(format!(
                "Up to {MAX_RECIPES} recipes can be saved"
            )));
        }
        let id = self.next_id;
        self.next_id = id
            .checked_add(1)
            .ok_or_else(|| RecipeError::Limit("Recipe IDs are exhausted".into()))?;
        self.recipes.push(UserRecipe {
            id,
            details,
            process,
        });
        Ok(id)
    }
    /// Replace the details and, when given, the settings of one recipe.
    pub fn update(
        &mut self,
        id: u64,
        details: RecipeDetails,
        process: Option<RecipeSettings>,
    ) -> Result<(), RecipeError> {
        let details = details.normalized()?;
        if let Some(process) = &process {
            process.validate()?;
        }
        let recipe = self
            .recipes
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or(RecipeError::NotFound(id))?;
        recipe.details = details;
        if let Some(process) = process {
            recipe.process = process;
        }
        Ok(())
    }
    /// Copy a recipe as "<name> copy"; the copy is not a favourite.
    pub fn duplicate(&mut self, id: u64) -> Result<u64, RecipeError> {
        let source = self.recipe(id)?.clone();
        let mut details = source.details;
        let base: String = details.name.chars().take(MAX_LABEL_CHARS - 5).collect();
        details.name = format!("{} copy", base.trim_end());
        self.add(details, source.process)
    }
    pub fn delete(&mut self, id: u64) -> Result<(), RecipeError> {
        self.recipe(id)?;
        self.recipes.retain(|r| r.id != id);
        self.favourites.retain(|f| *f != RecipeRef::User { id });
        Ok(())
    }
    /// Star or unstar a recipe. Returns whether anything changed.
    pub fn set_favourite(
        &mut self,
        recipe: RecipeRef,
        favourite: bool,
    ) -> Result<bool, RecipeError> {
        match recipe {
            RecipeRef::User { id } => {
                self.recipe(id)?;
            }
            RecipeRef::Catalogue {
                material_id,
                variant_id,
            } if material_id < 0 || variant_id < 0 => {
                return Err(invalid("Catalogue recipe IDs are not negative"));
            }
            RecipeRef::Catalogue { .. } => {}
        }
        if self.is_favourite(&recipe) == favourite {
            return Ok(false);
        }
        if favourite {
            if self.favourites.len() >= MAX_FAVOURITES {
                return Err(RecipeError::Limit(format!(
                    "Up to {MAX_FAVOURITES} recipes can be favourites"
                )));
            }
            self.favourites.push(recipe);
        } else {
            self.favourites.retain(|f| *f != recipe);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DEFAULT_CUT_PROCESS_SETTINGS, DEFAULT_SCORE_PROCESS_SETTINGS};

    fn details(name: &str) -> RecipeDetails {
        RecipeDetails {
            name: name.into(),
            material: "Birch plywood".into(),
            thickness_mm: Some(3.),
            notes: String::new(),
        }
    }

    #[test]
    fn edits_round_trip_through_the_stored_json() {
        let mut library = RecipeLibrary::default();
        let cut = library
            .add(
                details("  Birch cut "),
                RecipeSettings::Cut(DEFAULT_CUT_PROCESS_SETTINGS),
            )
            .unwrap();
        let score = library
            .add(
                RecipeDetails {
                    material: "Acrylic".into(),
                    thickness_mm: None,
                    ..details("Acrylic score")
                },
                RecipeSettings::Score(DEFAULT_SCORE_PROCESS_SETTINGS),
            )
            .unwrap();
        assert_eq!(library.recipe(cut).unwrap().details.name, "Birch cut");
        let copy = library.duplicate(cut).unwrap();
        assert_eq!(library.recipe(copy).unwrap().details.name, "Birch cut copy");
        assert!(
            library
                .set_favourite(RecipeRef::User { id: copy }, true)
                .unwrap()
        );
        let catalogue = RecipeRef::Catalogue {
            material_id: 7,
            variant_id: 17,
        };
        assert!(library.set_favourite(catalogue.clone(), true).unwrap());
        assert!(!library.set_favourite(catalogue.clone(), true).unwrap());
        library
            .update(
                score,
                RecipeDetails {
                    notes: "Masking on".into(),
                    ..details("Renamed")
                },
                Some(RecipeSettings::Fill(FillSettings::default())),
            )
            .unwrap();
        let order: Vec<_> = library.listed(false).iter().map(|r| r.id).collect();
        assert_eq!(order, [copy, cut, score], "favourites first, then material");
        assert_eq!(library.listed(true).len(), 1);

        let decoded = RecipeLibrary::decode(&library.encode()).unwrap();
        assert_eq!(decoded, library);
        library.delete(copy).unwrap();
        assert_eq!(library.favourites(), [catalogue]);
        assert_eq!(library.delete(copy), Err(RecipeError::NotFound(copy)));
        // IDs are never reused.
        let next = library
            .add(
                details("New"),
                RecipeSettings::Cut(DEFAULT_CUT_PROCESS_SETTINGS),
            )
            .unwrap();
        assert_eq!(next, copy + 1);
    }

    #[test]
    fn invalid_text_settings_and_stored_data_are_refused() {
        let mut library = RecipeLibrary::default();
        let cut = RecipeSettings::Cut(DEFAULT_CUT_PROCESS_SETTINGS);
        for bad in [
            details(" "),
            details(&"x".repeat(81)),
            details("Two\nlines"),
            RecipeDetails {
                thickness_mm: Some(0.),
                ..details("Thin")
            },
            RecipeDetails {
                notes: "n".repeat(2001),
                ..details("Long notes")
            },
        ] {
            assert!(matches!(
                library.add(bad, cut.clone()),
                Err(RecipeError::Invalid(_))
            ));
        }
        let mut score = DEFAULT_SCORE_PROCESS_SETTINGS;
        score.cut_options.kerf_enabled = true;
        assert!(
            library
                .add(details("Kerf"), RecipeSettings::Score(score))
                .is_err()
        );
        score = DEFAULT_SCORE_PROCESS_SETTINGS;
        score.power_percent = 150.;
        assert!(
            library
                .add(details("Hot"), RecipeSettings::Score(score))
                .is_err()
        );
        assert!(
            library
                .set_favourite(RecipeRef::User { id: 9 }, true)
                .is_err()
        );
        for stored in [
            r#"{"version":2,"next_id":1,"recipes":[],"favourites":[]}"#,
            r#"{"version":1,"next_id":1,"recipes":[],"favourites":[{"kind":"user","id":1}]}"#,
            r#"{"version":1,"next_id":1,"recipes":[],"favourites":[],"extra":1}"#,
        ] {
            assert!(
                RecipeLibrary::decode(stored.as_bytes()).is_err(),
                "{stored}"
            );
        }
        library.next_id = u64::MAX;
        assert!(matches!(
            library.add(details("Last"), cut),
            Err(RecipeError::Limit(_))
        ));
    }
}
