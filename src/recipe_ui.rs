//! The owner's recipes: "Save recipe" from the processing panel, and the
//! "My materials" and "Favourites" lists of the Material library. The library
//! itself, its checks and applying a recipe live in the engine.
use super::*;
use serde_json::Value;

const FIELDS: [&str; 4] = ["Name", "Material", "Thickness (mm, optional)", "Notes"];

/// The save or edit form. It belongs to the project it was opened in.
pub(super) struct RecipeForm {
    /// The recipe being edited; `None` saves the selection's settings as a new one.
    editing: Option<u64>,
    targets: Vec<SelectionTarget>,
    /// The document, revision and selection the targets were read from; a save
    /// is refused once any of them has changed.
    document_id: String,
    revision: u64,
    selection_epoch: u64,
    inputs: Vec<Entity<InputState>>,
    focus: FocusHandle,
    pub error: Option<String>,
    /// Save was sent and its reply hasn't arrived yet.
    pub pending: bool,
}

/// "Cut · 90 % · 6 mm/s · 2 passes" for a recipe's `process`.
pub(super) fn process_label(process: &Value) -> String {
    let settings = &process["settings"];
    let operation = match process["operation"].as_str() {
        Some("score") => "Score",
        Some("fill") => "Engrave",
        Some("cut") => "Cut",
        _ => "Image engrave",
    };
    let passes = settings["passes"].as_u64().unwrap_or(1);
    format!(
        "{operation} · {} % · {} mm/s · {passes} {}",
        settings["power_percent"].as_f64().unwrap_or_default(),
        settings["speed_mm_s"].as_f64().unwrap_or_default(),
        if passes == 1 { "pass" } else { "passes" }
    )
}

pub(super) fn recipe_subtitle(recipe: &Value) -> String {
    let details = &recipe["details"];
    let mut parts = vec![details["material"].as_str().unwrap_or_default().to_owned()];
    if let Some(thickness) = details["thickness_mm"].as_f64() {
        parts.push(format!("{thickness} mm"));
    }
    parts.push(process_label(&recipe["process"]));
    parts.join(" · ")
}

impl Studio {
    /// Open the form to save the selection's settings, or to edit a saved recipe.
    pub(super) fn open_recipe_form(
        &mut self,
        editing: Option<&Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if editing.is_none() {
            if let Some(reason) = self.composition_blocker() {
                self.message = reason.into();
                return;
            }
            if self.selection.observed.targets.is_empty() {
                self.message = "Select artwork to save its settings as a recipe".into();
                return;
            }
        }
        let canvas_material = self
            .document
            .material_contexts
            .iter()
            .find(|c| c.scope == lasercraft::output::OutputScope::PRIMARY)
            .and_then(|c| c.material.as_ref())
            .map(|m| m.name.clone())
            .unwrap_or_default();
        let values = match editing {
            Some(recipe) => {
                let details = &recipe["details"];
                [
                    details["name"].as_str().unwrap_or_default().to_owned(),
                    details["material"].as_str().unwrap_or_default().to_owned(),
                    details["thickness_mm"]
                        .as_f64()
                        .map(|t| t.to_string())
                        .unwrap_or_default(),
                    details["notes"].as_str().unwrap_or_default().to_owned(),
                ]
            }
            None => [String::new(), canvas_material, String::new(), String::new()],
        };
        let inputs = values
            .into_iter()
            .map(|value| {
                cx.new(|cx| {
                    let mut state = InputState::new(window, cx);
                    state.set_value(value, window, cx);
                    state
                })
            })
            .collect();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.recipe_form = Some(RecipeForm {
            editing: editing.and_then(|r| r["id"].as_u64()),
            targets: self.selection.observed.targets.clone(),
            document_id: self.metadata.document_id.clone(),
            revision: self.metadata.revision,
            selection_epoch: self.selection.observed.epoch,
            inputs,
            focus,
            error: None,
            pending: false,
        });
    }

    fn submit_recipe_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.recipe_form.as_mut().filter(|f| !f.pending) else {
            return;
        };
        let text = |index: usize| form.inputs[index].read(cx).value().trim().to_string();
        let thickness = text(2);
        let thickness = if thickness.is_empty() {
            None
        } else if let Ok(value) = thickness.parse::<f64>() {
            Some(value)
        } else {
            form.error = Some("Enter the thickness in mm, or leave it empty".into());
            return;
        };
        let mut details = json!({"name":text(0),"material":text(1),"notes":text(3)});
        if let Some(thickness) = thickness {
            details["thickness_mm"] = json!(thickness);
        }
        let (action, arguments) = match form.editing {
            Some(id) => ("update_user_recipe", json!({"id":id,"details":details})),
            None => (
                "save_user_recipe",
                json!({"details":details,"targets":form.targets,"expected_selection_epoch":form.selection_epoch}),
            ),
        };
        let command = match cmd::Command::parse(action, arguments) {
            Ok(command) => command,
            Err(error) => {
                form.error = Some(error.message);
                return;
            }
        };
        let saved = form.editing.is_none();
        // Saving reads the artwork's settings, so it is guarded like an edit.
        let request = CommandRequest {
            command,
            expected_document_id: saved.then(|| form.document_id.clone()),
            expected_revision: saved.then_some(form.revision),
            discard_document_id: None,
        };
        form.error = None;
        form.pending = true;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { handle.request(request) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                let Some(form) = studio.recipe_form.as_mut().filter(|f| f.pending) else {
                    return;
                };
                form.pending = false;
                if reply.ok {
                    studio.recipe_form = None;
                    studio.message = if saved {
                        "Recipe saved in My materials"
                    } else {
                        "Recipe updated"
                    }
                    .into();
                    studio.load_user_recipes(cx);
                } else if matches!(
                    reply.code.as_deref(),
                    Some("stale_revision" | "selection_changed")
                ) {
                    form.error = Some(
                        "The artwork changed after this form opened. Cancel, then save the recipe again."
                            .into(),
                    );
                } else {
                    form.error = reply.error.or_else(|| Some("Recipe not saved".into()));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Close the form when its project is no longer the open one.
    pub(super) fn retire_recipe_form(&mut self, document_id: &str) {
        if self
            .recipe_form
            .as_ref()
            .is_some_and(|form| form.document_id != document_id)
        {
            self.recipe_form = None;
            self.message = "Project changed; recipe not saved".into();
        }
    }

    /// Show the owner's recipes in the Material library list.
    pub(super) fn show_user_recipes(&mut self, favourites_only: bool, cx: &mut Context<Self>) {
        self.material.user_view = Some(favourites_only);
        self.load_user_recipes(cx);
        cx.notify();
    }

    pub(super) fn load_user_recipes(&mut self, cx: &mut Context<Self>) {
        let Some(favourites_only) = self.material.user_view.filter(|_| self.material.open) else {
            return;
        };
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move {
                    handle.request(cmd::Command::UserRecipes(cmd::UserRecipesArgs {
                        favourites_only,
                    }))
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if studio.material.user_view != Some(favourites_only) {
                    return;
                }
                match reply.result.filter(|_| reply.ok) {
                    Some(result) => {
                        let list = |key: &str| result[key].as_array().cloned().unwrap_or_default();
                        studio.material.user_recipes = list("recipes");
                        studio.material.catalogue_favourites = list("catalogue_favourites");
                    }
                    None => {
                        studio.material.message =
                            reply.error.unwrap_or_else(|| "Recipes unavailable".into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Change the library, then run `done` with the reply's result.
    fn change_recipes(
        &mut self,
        action: &str,
        arguments: Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Studio, &Value) + 'static,
    ) {
        let command = match cmd::Command::parse(action, arguments) {
            Ok(command) => command,
            Err(error) => {
                self.material.message = error.message;
                return;
            }
        };
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { handle.request(CommandRequest::from(command)) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                match reply.result.filter(|_| reply.ok) {
                    Some(result) => {
                        studio.material.message.clear();
                        done(studio, &result);
                        studio.load_user_recipes(cx);
                    }
                    None => {
                        studio.material.message =
                            reply.error.unwrap_or_else(|| "Recipes not changed".into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_favourite(&mut self, recipe: Value, favourite: bool, cx: &mut Context<Self>) {
        self.change_recipes(
            "set_recipe_favourite",
            json!({"recipe":recipe,"favourite":favourite}),
            cx,
            |_, _| {},
        );
    }

    /// Star or unstar row `index` of the shown catalogue recipes.
    fn star_catalogue_recipe(&mut self, index: usize, cx: &mut Context<Self>) {
        let (Some(material_id), Some(row)) =
            (self.material.material_id, self.material.recipes.get(index))
        else {
            return;
        };
        let favourite = row["favourite"] != true;
        let variant_id = row["id"].clone();
        self.change_recipes(
            "set_recipe_favourite",
            json!({"recipe":{"kind":"catalogue","material_id":material_id,"variant_id":variant_id},"favourite":favourite}),
            cx,
            move |studio, _| {
                if let Some(row) = studio
                    .material
                    .recipes
                    .iter_mut()
                    .find(|row| row["id"] == variant_id)
                {
                    row["favourite"] = json!(favourite);
                }
            },
        );
    }

    /// Apply to every object already using the recipe's process type, as a
    /// catalogue material does, then close the library.
    fn apply_saved_recipe(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.material.applying || self.material.busy {
            return;
        }
        // Like a catalogue material, only apply to the document and artwork
        // the browser was opened for.
        let Some(origin) = self
            .material
            .origin
            .clone()
            .filter(|_| self.material_origin_current())
        else {
            self.material.message =
                "Document or selection changed; close and reopen Material".into();
            return;
        };
        let request = CommandRequest {
            command: cmd::Command::ApplyUserRecipe(cmd::ApplyUserRecipeArgs {
                id,
                targets: None,
                expected_selection_epoch: None,
            }),
            expected_document_id: Some(origin.document_id),
            expected_revision: Some(origin.revision),
            discard_document_id: None,
        };
        self.material.applying = true;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { handle.request(request) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.material.applying = false;
                studio.refresh();
                if reply.ok {
                    studio.material.close();
                    studio.message = "Recipe applied".into();
                } else {
                    studio.material.message =
                        reply.error.unwrap_or_else(|| "Recipe not applied".into());
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn recipe_star(
        &self,
        id: String,
        starred: bool,
        cx: &mut Context<Self>,
        toggle: impl Fn(&mut Studio, &mut Context<Studio>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .px(px(4.))
            .text_size(px(15.))
            .cursor_pointer()
            .text_color(rgb(if starred {
                0xe0a100
            } else {
                palette().text_faint
            }))
            .child(if starred { "★" } else { "☆" })
            .on_click(cx.listener(move |this, _, _, cx| {
                toggle(this, cx);
                cx.stop_propagation();
            }))
    }

    /// The catalogue recipe row `index` with its star.
    pub(super) fn starred_variant(
        &self,
        index: usize,
        row: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> Div {
        let starred = self.material.recipes[index]["favourite"] == true;
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_1().min_w_0().child(row))
            .child(self.recipe_star(
                format!("material-variant-star-{index}"),
                starred,
                cx,
                move |this, cx| this.star_catalogue_recipe(index, cx),
            ))
    }

    fn recipe_action(
        &self,
        id: String,
        label: &'static str,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Studio, &mut Window, &mut Context<Studio>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .px(px(6.))
            .py(px(2.))
            .rounded(px(4.))
            .text_size(px(11.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(palette().accent_soft)))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                run(this, window, cx);
                cx.stop_propagation();
                cx.notify();
            }))
    }

    /// The list column of "My materials" or "Favourites".
    pub(super) fn user_recipe_list(&self, interactive: bool, cx: &mut Context<Self>) -> Div {
        let favourites_only = self.material.user_view == Some(true);
        let mut list = div().flex().flex_col().gap(px(6.));
        for recipe in &self.material.user_recipes {
            let Some(id) = recipe["id"].as_u64() else {
                continue;
            };
            let starred = recipe["favourite"] == true;
            let editable = recipe.clone();
            let mut row = div()
                .id(SharedString::from(format!("user-recipe-{id}")))
                .debug_selector(move || format!("user-recipe-{id}"))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(palette().divider))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(
                                    recipe["details"]["name"]
                                        .as_str()
                                        .unwrap_or_default()
                                        .to_owned(),
                                ),
                        )
                        .child(self.recipe_star(
                            format!("user-recipe-star-{id}"),
                            starred,
                            cx,
                            move |this, cx| {
                                this.set_favourite(json!({"kind":"user","id":id}), !starred, cx)
                            },
                        )),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette().text_muted))
                        .truncate()
                        .child(recipe_subtitle(recipe)),
                );
            if let Some(notes) = recipe["details"]["notes"].as_str() {
                row = row.child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette().text_muted))
                        .truncate()
                        .child(notes.to_owned()),
                );
            }
            if interactive {
                row = row.child(
                    div()
                        .flex()
                        .gap(px(4.))
                        .child(self.recipe_action(
                            format!("user-recipe-apply-{id}"),
                            "Apply",
                            cx,
                            move |this, _, cx| this.apply_saved_recipe(id, cx),
                        ))
                        .child(self.recipe_action(
                            format!("user-recipe-edit-{id}"),
                            "Edit",
                            cx,
                            move |this, window, cx| {
                                this.open_recipe_form(Some(&editable), window, cx)
                            },
                        ))
                        .child(self.recipe_action(
                            format!("user-recipe-duplicate-{id}"),
                            "Duplicate",
                            cx,
                            move |this, _, cx| {
                                this.change_recipes(
                                    "duplicate_user_recipe",
                                    json!({"id":id}),
                                    cx,
                                    |_, _| {},
                                )
                            },
                        ))
                        .child(self.recipe_action(
                            format!("user-recipe-delete-{id}"),
                            "Delete",
                            cx,
                            move |this, _, cx| {
                                this.change_recipes(
                                    "delete_user_recipe",
                                    json!({"id":id}),
                                    cx,
                                    |studio, _| studio.message = "Recipe deleted".into(),
                                )
                            },
                        )),
                );
            }
            list = list.child(row);
        }
        if favourites_only {
            for (index, favourite) in self.material.catalogue_favourites.iter().enumerate() {
                let (Some(material_id), variant_id) = (
                    favourite["material_id"].as_i64(),
                    favourite["variant_id"].clone(),
                ) else {
                    continue;
                };
                let starred = variant_id.as_i64();
                let name = if favourite["material"].is_null() {
                    format!("xTool material {material_id}")
                } else {
                    material_label(&favourite["material"])
                };
                list = list.child(
                    div()
                        .id(SharedString::from(format!("catalogue-favourite-{index}")))
                        .debug_selector(move || format!("catalogue-favourite-{index}"))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(rgb(palette().divider))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().truncate().child(name))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(palette().text_muted))
                                        .child(format!("xTool setting {variant_id}")),
                                ),
                        )
                        .child(self.recipe_star(
                            format!("catalogue-favourite-star-{index}"),
                            true,
                            cx,
                            move |this, cx| {
                                this.set_favourite(
                                    json!({"kind":"catalogue","material_id":material_id,"variant_id":variant_id}),
                                    false,
                                    cx,
                                )
                            },
                        ))
                        .when(interactive, |d| {
                            d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                                this.material.user_view = None;
                                this.material_recipes(material_id, starred, cx);
                                cx.notify();
                            }))
                        }),
                );
            }
        }
        if list_is_empty(&self.material, favourites_only) {
            list = list.child(
                div()
                    .id("user-recipes-empty")
                    .debug_selector(|| "user-recipes-empty".into())
                    .p(px(16.))
                    .text_color(rgb(palette().text_muted))
                    .whitespace_normal()
                    .child(if favourites_only {
                        "No favourites yet. Star a recipe to list it here."
                    } else {
                        "No saved recipes yet. Select artwork, then choose Save recipe in the settings panel."
                    }),
            );
        }
        list
    }

    pub(super) fn recipe_form_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let form = self.recipe_form.as_ref().unwrap();
        let mut fields = div().flex().flex_col().gap(px(8.));
        for (index, label) in FIELDS.into_iter().enumerate() {
            fields = fields.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_color(rgb(palette().text_muted)).child(label))
                    .child(
                        div()
                            .debug_selector(move || format!("recipe-field-{index}"))
                            .h(px(28.))
                            .border_1()
                            .border_color(rgb(palette().border))
                            .px(px(4.))
                            .child(Input::new(&form.inputs[index])),
                    ),
            );
        }
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(14.))
                .py(px(5.))
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(palette().border))
                .cursor_pointer()
                .child(label)
        };
        let panel = div()
            .w(px(380.))
            .p(px(18.))
            .bg(rgb(palette().panel))
            .rounded(px(10.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_size(px(12.))
            .id("recipe-form")
            .track_focus(&form.focus)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().text_size(px(14.)).child(if form.editing.is_some() {
                "Edit recipe"
            } else {
                "Save as recipe"
            }))
            .when(form.editing.is_none(), |panel| {
                panel.child(
                    div()
                        .text_color(rgb(palette().text_muted))
                        .child("Saves the selected artwork's processing settings in My materials."),
                )
            })
            .child(fields)
            .when_some(form.error.clone(), |panel, error| {
                panel.child(div().text_color(rgb(palette().danger)).child(error))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("recipe-form-cancel", "Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.recipe_form = None;
                            cx.notify();
                        },
                    )))
                    .child(if form.pending {
                        button("recipe-form-save", "Saving…").opacity(0.5)
                    } else {
                        button("recipe-form-save", "Save").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.submit_recipe_form(cx);
                                cx.notify();
                            },
                        ))
                    }),
            );
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x11182755))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .id("recipe-form-backdrop")
            .capture_action::<InputEscape>(cx.listener(|this, _, _, cx| {
                this.recipe_form = None;
                cx.stop_propagation();
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.recipe_form = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(panel)
    }
}

fn list_is_empty(material: &MaterialUi, favourites_only: bool) -> bool {
    material.user_recipes.is_empty()
        && (!favourites_only || material.catalogue_favourites.is_empty())
}
