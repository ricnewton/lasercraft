//! The owner's recipe library: save an object's settings, apply a saved recipe
//! and edit the library. One library is shared by every open project.
use super::*;
use crate::material_context::{EngravingStyle, ProfileOrigin, RetainedProfile, VectorOperation};
use crate::processing_clipboard::SkippedTarget;
use crate::recipe_library::{RecipeError, RecipeLibrary, RecipeSettings};
use std::sync::Mutex;

/// The library, or why it could not be read. Clones share one library.
#[derive(Clone)]
pub(crate) struct SharedRecipes(Arc<Mutex<Result<RecipeLibrary, String>>>);
impl Default for SharedRecipes {
    fn default() -> Self {
        Self::new(Ok(RecipeLibrary::default()))
    }
}
impl SharedRecipes {
    pub(super) fn new(library: Result<RecipeLibrary, String>) -> Self {
        Self(Arc::new(Mutex::new(library)))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AppliedUserRecipe {
    pub changed: bool,
    pub applied_ids: Vec<u64>,
    pub skipped: Vec<SkippedTarget>,
}

impl Controller {
    pub fn recipe_library(&self) -> Result<RecipeLibrary, RecipeError> {
        self.recipes
            .0
            .lock()
            .expect("recipe library lock")
            .clone()
            .map_err(RecipeError::Storage)
    }
    /// Edit a copy and store it before publishing it, so a failed write changes nothing.
    pub fn edit_recipe_library<T>(
        &mut self,
        edit: impl FnOnce(&mut RecipeLibrary) -> Result<T, RecipeError>,
    ) -> Result<(T, RecipeLibrary), RecipeError> {
        let mut shared = self.recipes.0.lock().expect("recipe library lock");
        let mut next = shared.clone().map_err(RecipeError::Storage)?;
        let value = edit(&mut next)?;
        if let Some(path) = &self.application_storage {
            crate::application_storage::save_recipe_library(path, &next)
                .map_err(|e| RecipeError::Storage(e.to_string()))?;
        }
        *shared = Ok(next.clone());
        Ok((value, next))
    }

    fn recipe_settings_of(&self, id: u64) -> Result<RecipeSettings, CompositionError> {
        if let Some(Shape::Bitmap { engrave, .. }) =
            self.document().shapes.iter().find(|s| s.id() == id)
        {
            return Ok(RecipeSettings::Bitmap(*engrave));
        }
        let binding = self.document().vector_assignment(id)?;
        Ok(match binding.active_operation {
            VectorOperation::Score => RecipeSettings::Score(binding.score.settings),
            VectorOperation::Fill => RecipeSettings::Fill(binding.fill.settings.clone()),
            VectorOperation::Cut => RecipeSettings::Cut(binding.cut.settings),
            VectorOperation::Foil => {
                return Err(CompositionError::validation(
                    "Recipes are for laser settings; Foil has none",
                ));
            }
            VectorOperation::Info => {
                return Err(CompositionError::validation(
                    "Recipes are for laser settings; Info has none",
                ));
            }
        })
    }

    /// The active processing settings shared by every target.
    pub fn capture_recipe_settings(
        &self,
        targets: &[SelectionTarget],
    ) -> Result<RecipeSettings, CompositionError> {
        let ids = composition::resolve_targets(self.document(), targets)?;
        let mut found: Option<RecipeSettings> = None;
        for id in ids {
            let settings = self.recipe_settings_of(id)?;
            if found.as_ref().is_some_and(|f| *f != settings) {
                return Err(CompositionError::validation(
                    "The selected objects have different settings; select one object",
                ));
            }
            found = Some(settings);
        }
        found.ok_or_else(|| CompositionError::validation("Select artwork to save its settings"))
    }

    /// Apply a saved recipe as one Undo step. With targets, vector targets take
    /// the recipe's operation and images take an image recipe. Without targets,
    /// it applies to every object of the active sheet already using the
    /// recipe's process type, as a catalogue material does.
    pub fn apply_user_recipe(
        &mut self,
        recipe_id: u64,
        targets: Option<&[SelectionTarget]>,
    ) -> Result<AppliedUserRecipe, CompositionError> {
        let recipe = self
            .recipe_library()
            .and_then(|library| library.recipe(recipe_id).cloned())
            .map_err(|e| CompositionError::validation(e.to_string()))?;
        self.composition_edit()?;
        let explicit = targets.is_some();
        let ids = match targets {
            Some(targets) => composition::resolve_targets(self.document(), targets)?,
            None => self.document().shapes.iter().map(Shape::id).collect(),
        };
        if ids.is_empty() {
            return Err(CompositionError::validation(
                "Select artwork to apply the recipe to",
            ));
        }
        let operation = recipe.process.vector_operation();
        let mut next = self.document().clone();
        let mut applied_ids = Vec::new();
        let mut skipped = Vec::new();
        for id in ids {
            let shape = next
                .shapes
                .iter_mut()
                .find(|s| s.id() == id)
                .ok_or_else(|| CompositionError::validation("Shape not found"))?;
            if let Shape::Bitmap { engrave, .. } = shape {
                match &recipe.process {
                    RecipeSettings::Bitmap(settings) => {
                        *engrave = *settings;
                        applied_ids.push(id);
                    }
                    _ if explicit => skipped.push(SkippedTarget {
                        id,
                        reason: "image",
                    }),
                    _ => {}
                }
                continue;
            }
            let Some(operation) = operation else {
                if explicit {
                    skipped.push(SkippedTarget {
                        id,
                        reason: "vector",
                    });
                }
                continue;
            };
            let fill_eligible = operation != VectorOperation::Fill
                || crate::engraving_geometry::shape_geometry(shape)
                    .map_err(|e| CompositionError::validation(e.to_string()))?
                    .fill_eligible;
            let binding = next
                .processing_settings
                .iter_mut()
                .find(|b| b.shape_id == id)
                .ok_or_else(|| {
                    CompositionError::validation("Vector processing binding is missing")
                })?;
            if !explicit && binding.active_operation != operation {
                continue;
            }
            binding.active_operation = operation;
            match &recipe.process {
                RecipeSettings::Score(settings) => binding.score = custom(*settings),
                RecipeSettings::Cut(settings) => binding.cut = custom(*settings),
                RecipeSettings::Fill(settings) => {
                    binding.fill = custom(settings.clone());
                    if !fill_eligible {
                        binding.fill.settings.engraving_style = EngravingStyle::Outline;
                    }
                }
                RecipeSettings::Bitmap(_) => unreachable!("image recipes have no vector operation"),
            }
            applied_ids.push(id);
        }
        if applied_ids.is_empty() {
            return Err(CompositionError::validation(if explicit {
                "This recipe doesn't apply to the selected artwork"
            } else {
                "No artwork uses this recipe's process type"
            }));
        }
        if next == *self.document {
            return Ok(AppliedUserRecipe {
                changed: false,
                applied_ids,
                skipped,
            });
        }
        self.validate_document_candidate(&mut next)?;
        let history_stamp = self.reserve_history_stamp()?;
        let before = self.snapshot();
        self.remember_processing_changes(&next)?;
        self.clipboard.edited();
        self.document = Arc::new(next);
        self.playback = None;
        self.push_history(before, self.snapshot(), None, history_stamp);
        Ok(AppliedUserRecipe {
            changed: true,
            applied_ids,
            skipped,
        })
    }
}

fn custom<T>(settings: T) -> RetainedProfile<T> {
    RetainedProfile {
        settings,
        origin: ProfileOrigin::Custom,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe_library::{RecipeDetails, RecipeRef};
    const PNG: &[u8] =
        include_bytes!("../../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png");

    #[test]
    fn image_recipes_apply_to_images_only_and_persist_across_a_restart() {
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/storage-tests")
            .join(format!("recipes-{:032x}", rand::random::<u128>()));
        let path = directory.join("library.sqlite3");
        let mut c = Controller::new();
        c.use_application_storage(path.clone()).unwrap();
        let image = c
            .import_bitmap(PNG, crate::raster::BitmapImportOptions::default())
            .unwrap()
            .id;
        let line = c.add_rectangle(10., 10., 5., 5.).unwrap();
        let engrave = crate::raster::EngraveSettings {
            power_percent: 42.,
            ..Default::default()
        };
        let image_target = [SelectionTarget::Shape { id: image }];
        let settings = RecipeSettings::Bitmap(engrave);
        let (id, _) = c
            .edit_recipe_library(|library| {
                library.add(
                    RecipeDetails {
                        name: "Photo".into(),
                        material: "Slate".into(),
                        thickness_mm: None,
                        notes: String::new(),
                    },
                    settings.clone(),
                )
            })
            .unwrap();
        let applied = c.apply_user_recipe(id, None).unwrap();
        assert_eq!(applied.applied_ids, [image]);
        assert_eq!(c.capture_recipe_settings(&image_target).unwrap(), settings);
        let both = [image_target[0], SelectionTarget::Shape { id: line }];
        assert!(c.capture_recipe_settings(&both).is_err(), "mixed settings");
        let applied = c.apply_user_recipe(id, Some(&both)).unwrap();
        assert!(!applied.changed);
        assert_eq!(applied.skipped[0].id, line);
        assert!(c.apply_user_recipe(id, Some(&both[1..])).is_err());

        // A restarted application reads the same library; an unreadable one is
        // kept as it is and refuses edits.
        let mut restarted = Controller::new();
        restarted.use_application_storage(path.clone()).unwrap();
        assert_eq!(
            restarted.recipe_library().unwrap(),
            c.recipe_library().unwrap()
        );
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE settings SET value='{\"version\":9}' WHERE key='material_recipes'",
                [],
            )
            .unwrap();
        let mut broken = Controller::new();
        assert!(broken.use_application_storage(path.clone()).is_err());
        assert!(
            broken.material_catalogue().is_some(),
            "starter set still loads"
        );
        assert!(broken.edit_recipe_library(|l| l.delete(id)).is_err());
        assert!(crate::application_storage::recipe_library(&path).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn an_unreadable_saved_library_still_lists_catalogue_settings() {
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/storage-tests")
            .join(format!("recipes-{:032x}", rand::random::<u128>()));
        let path = directory.join("library.sqlite3");
        let mut c = Controller::new();
        c.use_application_storage(path.clone()).unwrap();
        c.edit_recipe_library(|library| {
            library.set_favourite(
                RecipeRef::Catalogue {
                    material_id: 900001,
                    variant_id: 1,
                },
                true,
            )
        })
        .unwrap();
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE settings SET value='{\"version\":9}' WHERE key='material_recipes'",
                [],
            )
            .unwrap();
        let mut broken = Controller::new();
        assert!(broken.use_application_storage(path).is_err());
        let page = crate::automation::run_action(
            &mut broken,
            "material_recipes",
            serde_json::json!({"material_id":900001,"limit":20}),
        )
        .unwrap();
        let recipes = page["recipes"].as_array().unwrap();
        assert!(!recipes.is_empty());
        assert!(recipes.iter().all(|r| r["favourite"] == false));
        assert!(page["favourites_error"].is_string());
        let saved =
            crate::automation::run_action(&mut broken, "user_recipes", serde_json::json!({}));
        assert_eq!(saved.unwrap_err().code, "storage_error");
        std::fs::remove_dir_all(directory).unwrap();
    }
}
