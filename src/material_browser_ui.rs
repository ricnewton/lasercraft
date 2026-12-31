//! The Materials browser: catalogue search, recipe pages and applying a recipe.
use super::*;

impl Studio {
    pub(super) fn open_materials(&mut self, cx: &mut Context<Self>) {
        self.editor_menu = None;
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        self.material_navigation = None;
        self.material.clear_choices();
        self.material.material_id = None;
        self.material.selected_identity = None;
        self.material.restore_on_search = None;
        self.material.origin = None;
        self.material.open = true;
        self.material.opening = true;
        self.material.message = "Opening Material…".into();
        self.material.module = self.material_module();
        self.material
            .observe_digest(self.handle.editor().catalogue_digest.clone());
        let generation = self.material.next_request();
        let handle = self.handle.clone();
        let request = CommandRequest {
            command: cmd::Command::SelectTargets(cmd::SelectTargetsArgs {
                targets: Vec::new(),
                change: lasercraft::composition::SelectionChange::Replace,
                expected_selection_epoch: Some(self.selection.observed.epoch),
            }),
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        cx.spawn(async move |view, cx| {
            let (selection, state) = cx
                .background_executor()
                .spawn(async move {
                    let selection = handle.request(request);
                    let state = selection.ok.then(|| {
                        handle.request(CommandRequest {
                            command: cmd::Command::CanvasMaterialState(cmd::ScopeArgs {
                                scope: lasercraft::output::OutputScope::PRIMARY,
                            }),
                            expected_document_id: Some(selection.session.document_id.clone()),
                            expected_revision: Some(selection.session.revision),
                            discard_document_id: None,
                        })
                    });
                    (selection, state)
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if !studio.material.open || studio.material.generation != generation {
                    return;
                }
                studio.material.opening = false;
                studio.material.busy = false;
                studio.refresh();
                let accepted = selection_ui::Observed::reply(&selection);
                if let (Some(accepted), Some(state)) = (accepted, state)
                    && state.ok
                    && accepted.targets.is_empty()
                    && state.session.document_id == accepted.document_id
                    && state.session.revision == accepted.revision
                    && let Some(result) = state.result
                    && result["selection_epoch"].as_u64() == Some(accepted.epoch)
                    && let Some(fingerprint) = result["context_fingerprint"].as_str()
                {
                    studio.pending_selection = Some((
                        accepted.clone(),
                        Transition::Selected {
                            last: None,
                            shift: false,
                        },
                    ));
                    studio.refresh();
                    studio.material.origin = Some(material_ui::MaterialOrigin {
                        document_id: accepted.document_id,
                        revision: accepted.revision,
                        selection_epoch: accepted.epoch,
                        context_fingerprint: fingerprint.into(),
                    });
                    studio.material.message.clear();
                    let retained = result["contexts"].as_array().and_then(|contexts| {
                        contexts
                            .iter()
                            .filter_map(|value| {
                                serde_json::from_value::<
                                    lasercraft::material_context::MaterialContext,
                                >(value.clone())
                                .ok()
                            })
                            .find(|context| {
                                context.scope == lasercraft::output::OutputScope::PRIMARY
                            })
                    });
                    studio.material_search(cx);
                    studio.material.restore_on_search = retained;
                } else {
                    studio.material.message = selection.error.unwrap_or_else(|| {
                        "Document or selection changed; close and reopen Material".into()
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// The configured machine's module, else the one the design already uses.
    fn material_module(&self) -> lasercraft::material_context::LaserModule {
        use lasercraft::material_context::{LaserModule, ProfileOrigin, VectorOperation};
        if self.handle.device().connection.configured {
            return LaserModule::from_power_w(self.handle.module_power_w());
        }
        self.document
            .material_contexts
            .first()
            .and_then(|context| context.defaults.as_ref())
            .and_then(|defaults| {
                [
                    VectorOperation::Score,
                    VectorOperation::Fill,
                    VectorOperation::Cut,
                ]
                .into_iter()
                .find_map(|operation| match defaults.origin(operation) {
                    ProfileOrigin::OfficialRecipe { provenance } => {
                        LaserModule::from_code(&provenance.recipe_key.laser_power_code)
                    }
                    _ => None,
                })
            })
            .unwrap_or_default()
    }
    /// States which laser module the settings are for. The machine decides it.
    fn material_module_note(&self) -> Div {
        let code = self.material.module.code();
        let configured = self.handle.device().connection.configured;
        div()
            .debug_selector(|| "material-module".into())
            .text_size(px(12.))
            .text_color(rgb(palette().text_muted))
            .child(if configured {
                format!("Settings for your {code} W laser.")
            } else {
                format!("Settings for the {code} W laser. Connect your machine to use the settings of its laser.")
            })
    }
    pub(super) fn material_origin_current(&self) -> bool {
        self.material.origin.as_ref().is_some_and(|o| {
            o.current(
                &self.metadata,
                self.selection.observed.epoch,
                &self.document.material_context_fingerprint(),
            )
        })
    }
    pub(super) fn material_preview(&mut self, cx: &mut Context<Self>) {
        if !self.material.open || self.material.applying || !self.material_origin_current() {
            return;
        }
        // The machine may have connected since the window opened.
        self.material.select_module(self.material_module());
        let Some(arguments) = self.material.global_arguments() else {
            return;
        };
        let origin = self.material.origin.clone().unwrap();
        let request = origin.request("preview_canvas_material", arguments.clone());
        let generation = self.material.next_request();
        self.material.preview = None;
        self.material.preview_arguments = None;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { handle.request(request) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if !studio.material.open || studio.material.generation != generation {
                    return;
                }
                studio.material.busy = false;
                if studio.material.origin.as_ref() != Some(&origin)
                    || !studio.material_origin_current()
                {
                    studio.material.message =
                        "Document or selection changed; close and reopen Material".into();
                } else if reply.ok {
                    studio.material.preview = reply.result;
                    studio.material.preview_arguments = Some(arguments);
                    studio.material.message.clear();
                    if studio.material.apply_on_preview {
                        studio.material.apply_on_preview = false;
                        studio.apply_canvas_material(cx);
                    }
                } else {
                    studio.material.apply_on_preview = false;
                    studio.material.message = reply
                        .error
                        .unwrap_or_else(|| "Material preview unavailable".into());
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn apply_canvas_material(&mut self, cx: &mut Context<Self>) {
        if self.material.busy || self.material.applying || !self.material_origin_current() {
            return;
        }
        // Another module was connected: show its settings before applying them.
        if self.material.select_module(self.material_module()) {
            self.material_preview(cx);
            cx.notify();
            return;
        }
        let Some(arguments) = self
            .material
            .global_arguments()
            .filter(|a| Some(a) == self.material.preview_arguments.as_ref())
        else {
            return;
        };
        if self.material.preview.is_none() {
            return;
        }
        let origin = self.material.origin.clone().unwrap();
        let prior_feedback = self.message.text.clone();
        let request = self
            .material
            .origin
            .as_ref()
            .unwrap()
            .request("apply_canvas_material", arguments);
        let generation = self.material.next_request();
        self.material.applying = true;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { handle.request(request) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if studio.material.generation != generation {
                    return;
                }
                studio.finish_material_completion(MaterialCompletion {
                    origin,
                    reply,
                    prior_feedback,
                });
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn finish_material_completion(&mut self, completion: MaterialCompletion) {
        let editor = self.handle.editor();
        let (document, vector, metadata) = (
            (*editor.document).clone(),
            editor.vector.clone(),
            editor.metadata.clone(),
        );
        let disposition = material_ui::completion_disposition(
            &completion.origin,
            &completion.reply,
            &metadata,
            vector.selection_epoch,
            &document.material_context_fingerprint(),
            vector.selection_targets.is_empty(),
        );
        self.install_editor_snapshot(document, vector, metadata);
        self.material.applying = false;
        self.material.busy = false;
        match disposition {
            material_ui::CompletionDisposition::CurrentSuccess => {
                self.material.close();
                if self.message == completion.prior_feedback {
                    self.message = Notice::done(material_ui::applied_message(
                        completion.reply.result.as_ref(),
                    ));
                }
            }
            material_ui::CompletionDisposition::CurrentFailure => {
                self.material.message = completion
                    .reply
                    .error
                    .unwrap_or_else(|| "Material could not be applied".into());
            }
            material_ui::CompletionDisposition::Obsolete => {
                self.material.close();
            }
        }
    }
    pub(super) fn ensure_material_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.material_search_input.is_some() {
            return;
        }
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search Materials")
                .validate(|text, _| text.len() <= 200 && !text.chars().any(char::is_control))
        });
        self.material_search_subscription =
            Some(
                cx.subscribe_in(&input, window, |this: &mut Studio, input, event, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.cancel_clipboard();
                        this.material.user_view = None;
                        this.material.query = input.read(cx).value().to_string();
                        this.material.material_offset = 0;
                        if !this.material.opening && !this.material.applying {
                            this.material_search(cx);
                        }
                    }
                }),
            );
        self.material_search_input = Some(input);
    }
    /// Follows the catalogue, the material origin and the selected material
    /// name as editor and job snapshots are published.
    pub(super) fn observe_material(&mut self, cx: &mut Context<Self>) {
        if self.material.applying || self.material.opening {
            return;
        }
        if !self.material.busy
            && self
                .material
                .observe_digest(self.handle.editor().catalogue_digest.clone())
        {
            if self.material.open {
                self.material_search(cx);
            }
            cx.notify();
        }
        // Clearing the selection can be accepted before the GUI snapshot catches
        // up. Resume the initial preview only once that exact origin is current;
        // a refusal remains visible and is never automatically retried.
        if self.material.open
            && !self.material.busy
            && self.material.preview.is_none()
            && self.material.message.is_empty()
            && self.material_origin_current()
        {
            self.material_preview(cx);
        }
        let Some(mode) = self
            .document
            .processing_settings(self.selected)
            .ok()
            .map(|settings| settings.active_mode)
        else {
            return;
        };
        let Some(entry) = self
            .document
            .material_assignments()
            .into_iter()
            .find(|entry| entry.shape_id == self.selected && entry.mode == mode)
        else {
            return;
        };
        let snapshot = entry.catalogue_snapshot_sha256.clone();
        let material_id = entry.recipe_key.material_id;
        let Some(generation) = self.material.begin_name_lookup(&snapshot, material_id) else {
            return;
        };
        let handle = self.handle.clone();
        let requested_snapshot = snapshot.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move {
                    handle.request(cmd::Command::MaterialSummary(cmd::MaterialSummaryArgs {
                        material_id,
                        expected_snapshot_sha256: requested_snapshot,
                    }))
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if studio
                    .material
                    .accept_name_lookup(generation, &snapshot, material_id, &reply)
                {
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(super) fn material_request(
        &mut self,
        action: &str,
        arguments: serde_json::Value,
        kind: RequestKind,
        cx: &mut Context<Self>,
    ) {
        if !self.material.open {
            return;
        }
        if matches!(kind, RequestKind::Search | RequestKind::Recipes) {
            self.material.staged = None;
        }
        let command = match cmd::Command::parse(action, arguments) {
            Ok(command) => command,
            Err(error) => {
                self.message = Notice::error(error.message);
                return;
            }
        };
        let generation = self.material.next_request();
        let handle = self.handle.clone();
        let request = CommandRequest::from(command);
        cx.spawn(async move |view, cx| {
            if kind == RequestKind::Search {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
                let current = view
                    .update(cx, |studio, _| {
                        studio.material.open && studio.material.generation == generation
                    })
                    .unwrap_or(false);
                if !current {
                    return;
                }
            }
            let mut retries = 0;
            let reply = loop {
                let worker = handle.clone();
                let pending = request.clone();
                let reply = cx
                    .background_executor()
                    .spawn(async move { worker.request(pending) })
                    .await;
                if reply.code.as_deref() != Some("material_browser_busy") || retries >= 120 {
                    break reply;
                }
                retries += 1;
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
                let current = view
                    .update(cx, |studio, _| {
                        studio.material.open && studio.material.generation == generation
                    })
                    .unwrap_or(false);
                if !current {
                    return;
                }
            };
            let _ = view.update(cx, |studio, cx| {
                if studio.material.accept(generation, kind, &reply) {
                    if matches!(kind, RequestKind::Status | RequestKind::Load) {
                        studio.material_search(cx);
                    }
                    if kind == RequestKind::Search
                        && reply.ok
                        && let Some(context) = studio.material.restore_on_search.take()
                    {
                        studio.material.restore_context(context);
                        // List its settings too; that reply previews them.
                        if let Some(id) = studio.material.material_id {
                            studio.material_request(
                                "material_recipes",
                                json!({"material_id":id,"offset":0,"limit":20}),
                                RequestKind::Recipes,
                                cx,
                            );
                            cx.notify();
                            return;
                        }
                    }
                    if kind == RequestKind::Recipes
                        && let Some(variant) = studio.material.starred_variant.take()
                        && let Some(index) = studio
                            .material
                            .recipes
                            .iter()
                            .position(|r| r["id"] == variant)
                    {
                        studio.material.stage_global(index);
                    }
                    if matches!(kind, RequestKind::Search | RequestKind::Recipes) {
                        studio.material_preview(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(super) fn material_search(&mut self, cx: &mut Context<Self>) {
        self.material.restore_on_search = None;
        self.material.clear_choices();
        self.material.material_id = None;
        self.material.recipes.clear();
        self.material.staged = None;
        let args = self.material.search_arguments();
        self.material_request("search_materials", args, RequestKind::Search, cx);
    }
    /// Open a material's settings. Without a starred variant its defaults are
    /// applied once previewed; a starred variant is selected instead and
    /// nothing is applied until Apply.
    pub(super) fn material_recipes(
        &mut self,
        id: i64,
        starred: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        self.material.clear_choices();
        self.material.material_id = Some(id);
        self.material.recipe_offset = 0;
        self.material.staged = None;
        self.material.apply_on_preview = starred.is_none();
        self.material.starred_variant = starred;
        self.material_request(
            "material_recipes",
            json!({"material_id":id,"offset":0,"limit":20}),
            RequestKind::Recipes,
            cx,
        );
    }
    pub(super) fn material_open_cache(&mut self, cx: &mut Context<Self>) {
        let generation = self.material.generation;
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open offline material cache".into()),
        });
        cx.spawn(async move |view, cx| {
            let result = prompt.await;
            let _ = view.update(cx, |studio, cx| {
                if !studio.material.open
                    || studio.material.generation != generation
                    || studio.material.applying
                {
                    return;
                }
                if let Ok(Ok(Some(mut paths))) = result
                    && let Some(path) = paths.pop()
                {
                    if let Some(path) = path.to_str() {
                        studio.material_request(
                            "load_material_catalogue",
                            json!({"path":path}),
                            RequestKind::Load,
                            cx,
                        );
                    } else {
                        studio.material.message = "Cache path is not valid UTF-8".into();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    #[cfg(test)]
    pub(super) fn material_apply(&mut self) {
        if self.queued_history.is_some() {
            self.message = Notice::info("Wait for Undo or Redo before applying a recipe");
            return;
        }
        if self.selection.observed.targets.len() > 1 {
            self.message = Notice::info("Select one outline to edit settings");
            return;
        }
        let Some(staged) = self.material.staged.clone() else {
            return;
        };
        if self.material.digest.as_deref() != Some(staged.snapshot.as_str())
            || self.selected == 0
            || !self
                .document
                .shapes
                .iter()
                .any(|shape| shape.id() == self.selected && !matches!(shape, Shape::Bitmap { .. }))
        {
            self.material.message = "Select a vector outline and an exact supported recipe".into();
            return;
        }
        self.dispatch_edit("apply_material_recipe", json!({"targets":[{"kind":"shape","id":self.selected}],"expected_catalogue_sha256":staged.snapshot,"recipe_key":staged.key,"variant_id":staged.variant_id}));
        self.material.message = self.message.text.clone();
    }
    pub(super) fn material_illustration(size: f32, unknown: bool) -> impl IntoElement {
        div()
            .w(px(size))
            .h(px(size))
            .flex_shrink_0()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette().divider))
            .bg(rgb(palette().window))
            .flex()
            .items_center()
            .justify_center()
            .when(!unknown && size > 32., |d| {
                d.child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette().text_muted))
                        .child("Image unavailable"),
                )
            })
            .when(unknown, |d| {
                d.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let pad = size * 0.14;
                            let edge = size - pad * 2.;
                            let origin =
                                point(bounds.origin.x + px(pad), bounds.origin.y + px(pad));
                            let mut path = PathBuilder::stroke(px((size / 80.).max(1.)));
                            for (a, b) in [
                                ((0., 0.), (edge, 0.)),
                                ((edge, 0.), (edge, edge)),
                                ((edge, edge), (0., edge)),
                                ((0., edge), (0., 0.)),
                            ] {
                                path.move_to(point(origin.x + px(a.0), origin.y + px(a.1)));
                                path.line_to(point(origin.x + px(b.0), origin.y + px(b.1)));
                            }
                            let inset = edge * 0.045;
                            let span = edge - inset * 2.;
                            let mut d = 0.;
                            while d < span * 2. {
                                let x0 = (d - span).max(0.);
                                let y0 = d.min(span);
                                let x1 = d.min(span);
                                let y1 = (d - span).max(0.);
                                path.move_to(point(
                                    origin.x + px(inset + x0),
                                    origin.y + px(inset + y0),
                                ));
                                path.line_to(point(
                                    origin.x + px(inset + x1),
                                    origin.y + px(inset + y1),
                                ));
                                d += edge * 0.095;
                            }
                            if let Ok(path) = path.build() {
                                window.paint_path(path, rgb(palette().text_faint));
                            }
                        },
                    )
                    .w(px(size))
                    .h(px(size)),
                )
            })
    }
    pub(super) fn material_capability_cell(
        &self,
        id: &'static str,
        available: bool,
        hint: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex_1()
            .min_w(px(0.))
            .flex()
            .justify_center()
            .when(available, |d| d.child(icon(Icon::Check, palette().success)))
            .when(!available, |d| {
                d.text_color(rgb(palette().text_muted)).child("—")
            })
            .on_hover(Studio::hint(hint, cx))
    }
    pub(super) fn unavailable_material_control(
        &self,
        label: &'static str,
        hint: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(SharedString::from(format!("material-unavailable-{label}")))
            .px(px(8.))
            .py(px(7.))
            .text_color(rgb(palette().text_faint))
            .cursor(CursorStyle::OperationNotAllowed)
            .when(matches!(label, "Filter" | "Help" | "Grid"), |d| {
                d.child(icon(
                    match label {
                        "Filter" => Icon::Filter,
                        "Help" => Icon::Help,
                        _ => Icon::Grid,
                    },
                    palette().text_faint,
                ))
            })
            .when(label == "Add Material", |d| {
                d.flex()
                    .items_center()
                    .gap(px(5.))
                    .child(icon(Icon::Plus, palette().text_faint))
                    .border_1()
                    .border_color(rgb(palette().divider))
                    .rounded(px(5.))
            })
            .when(!matches!(label, "Filter" | "Help" | "Grid"), |d| {
                d.child(label)
            })
            .on_hover(Studio::hint(hint, cx))
    }
    pub(super) fn ensure_material_navigation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let identity = self.material.navigation_identity();
        if self
            .material_navigation
            .as_ref()
            .is_some_and(|nav| nav.identity == identity)
        {
            return;
        }
        let scroll = ScrollHandle::new();
        let groups =
            std::array::from_fn(|_| MaterialNavigationTarget::new(&scroll, false, window, cx));
        let recipes = self
            .material
            .recipes
            .iter()
            .map(|_| MaterialNavigationTarget::new(&scroll, true, window, cx))
            .collect();
        // Dropping the previous content retires its subscriptions and scroll handle,
        // including any already queued anchor callback for an obsolete page.
        self.material_navigation = Some(MaterialNavigation {
            identity,
            scroll,
            groups,
            recipes,
        });
    }
    pub(super) fn material_browser(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_material_search(window, cx);
        self.ensure_material_navigation(window, cx);
        let navigation = self.material_navigation.as_ref().unwrap();
        let required_target = self
            .material
            .first_required_setting()
            .map(|(operation, recipe)| {
                let group = match operation {
                    lasercraft::material_context::VectorOperation::Score
                    | lasercraft::material_context::VectorOperation::Foil
                    | lasercraft::material_context::VectorOperation::Info => 0,
                    lasercraft::material_context::VectorOperation::Fill => 1,
                    lasercraft::material_context::VectorOperation::Cut => 2,
                };
                let target = recipe.map_or(&navigation.groups[group], |index| {
                    &navigation.recipes[index]
                });
                (operation, target.focus.clone(), target.anchor.clone())
            });
        let width = (f32::from(window.viewport_size().width) - 24.).max(1.);
        let height = (f32::from(window.viewport_size().height) - 24.).max(1.);
        let navigation_width = (width * 0.145).clamp(150., 220.);
        let list_width = (width * 0.31).clamp(300., 440.);
        let interactive =
            self.material.origin.is_some() && !self.material.opening && !self.material.applying;
        self.material_search_input
            .as_ref()
            .unwrap()
            .update(cx, |state, cx| state.set_disabled(!interactive, cx));
        let current = self.material_origin_current();
        let can_apply = self.material.ready_to_apply(current);
        let retained = self
            .document
            .material_contexts
            .iter()
            .find(|c| c.scope == lasercraft::output::OutputScope::PRIMARY)
            .and_then(|c| c.material.as_ref());
        let capabilities = self.material.capabilities(current, retained);
        let current_material_name = retained.map_or("Unknown Material", |m| m.name.as_str());
        let title = self
            .material
            .material_id
            .and_then(|id| {
                self.material
                    .materials
                    .iter()
                    .find(|r| r["id"].as_i64() == Some(id))
            })
            .map(material_label)
            .or_else(|| {
                self.material
                    .selected_identity
                    .as_ref()
                    .filter(|material| Some(material.id) == self.material.material_id)
                    .map(|material| material.name.clone())
            })
            .unwrap_or_else(|| "Unknown Material".into());
        let mut list = div().flex().flex_col();
        list = list.child(
            div()
                .id("material-unknown")
                .focusable()
                .tab_stop(true)
                .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                .h(px(40.))
                .flex_shrink_0()
                .px(px(12.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(if self.material.material_id.is_none() {
                    palette().success
                } else {
                    palette().panel
                }))
                .bg(rgb(palette().window))
                .gap(px(8.))
                .child(Self::material_illustration(18., true))
                .child(div().child("Unknown Material"))
                .when(self.material.material_id.is_none(), |d| {
                    d.child(icon(Icon::Check, palette().success))
                })
                .when(interactive, |d| {
                    d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                        this.material.material_id = None;
                        this.material.recipes.clear();
                        this.material.clear_choices();
                        this.material_preview(cx);
                        cx.notify();
                    }))
                }),
        );
        for row in &self.material.materials {
            let Some(id) = row["id"].as_i64() else {
                continue;
            };
            list = list.child(
                div()
                    .id(SharedString::from(format!("material-{id}")))
                    .debug_selector(move || format!("material-{id}"))
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                    .h(px(40.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(rgb(if self.material.material_id == Some(id) {
                        palette().success
                    } else {
                        palette().panel
                    }))
                    .hover(|s| s.bg(rgb(palette().window)))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(self.material_photograph(24., Some(row)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(material_label(row)),
                    )
                    .when(self.material.material_id == Some(id), |d| {
                        d.child(icon(Icon::Check, palette().success))
                    })
                    .when(interactive, |d| {
                        d.cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.material_recipes(id, None, cx);
                                cx.notify();
                            }))
                    }),
            );
        }
        if self.material.materials.is_empty() && !self.material.busy {
            list = list.child(
                div()
                    .p(px(16.))
                    .text_color(rgb(palette().text_muted))
                    .child(
                        "No materials found. Browse online or choose Recent for saved materials.",
                    ),
            );
        }
        let description = if self.material.material_id.is_none() {
            "No recommended parameters for Unknown Material. Change material or set parameters manually."
        } else {
            "Selecting a material applies its presets and keeps each artwork’s process type."
        };
        let function_width = (width - navigation_width - list_width - 104.) * 0.48;
        let mut comparison = div()
            .flex()
            .flex_col()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette().divider))
            .p(px(16.));
        comparison = comparison.child(
            div()
                .flex()
                .gap(px(12.))
                .pb(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(
                    div()
                        .w(px(function_width))
                        .flex_shrink_0()
                        .child("Function"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_center()
                        .child(current_material_name.to_owned()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_center()
                        .child("Recommended"),
                ),
        );
        for (
            label,
            subtitle,
            row_icon,
            current_available,
            recommended_available,
            current_id,
            recommended_id,
        ) in [
            (
                "One-click set",
                "One-Click Apply Recommended Settings",
                Icon::Settings,
                capabilities.current_one_click,
                capabilities.recommended_one_click,
                "material-current-one-click",
                "material-recommended-one-click",
            ),
            (
                "Preview",
                "Preview the Effect of the Settings",
                Icon::Path,
                capabilities.effect_preview,
                capabilities.effect_preview,
                "material-current-effect-preview",
                "material-recommended-effect-preview",
            ),
        ] {
            let current_hint = if label == "Preview" {
                "Material-effect preview is not yet available"
            } else if current_available {
                "Current material settings have been checked for this document"
            } else {
                "Select a material from the matching library to apply its presets"
            };
            let recommended_hint = if label == "Preview" {
                "Material-effect preview is not yet available"
            } else if recommended_available {
                "Material presets have been checked for this document"
            } else if self.material.material_id.is_none() {
                "Unknown Material has no recommended settings"
            } else if self.material.choice_count() < 3 {
                "Select a material to check its presets automatically"
            } else {
                "Settings must pass the current document check before Apply"
            };
            comparison = comparison.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_h(px(76.))
                    .py(px(12.))
                    .border_t_1()
                    .border_color(rgb(palette().divider))
                    .child(
                        div()
                            .w(px(function_width))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(icon(row_icon, palette().text_muted))
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette().text_muted))
                                    .child(subtitle),
                            ),
                    )
                    .child(self.material_capability_cell(
                        current_id,
                        current_available,
                        current_hint,
                        cx,
                    ))
                    .child(self.material_capability_cell(
                        recommended_id,
                        recommended_available,
                        recommended_hint,
                        cx,
                    )),
            );
        }
        let comparison_panel = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Difference Comparison"),
            )
            .child(comparison);
        let mut details = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(self.material_module_note());
        if self.material.material_id.is_some()
            && !self.material.choices.is_empty()
            && self.material.choice_count() < 3
            && !self.material.apply_on_preview
            && !self.material.applying
            && !self.material.busy
        {
            details = details.child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Alternative settings"),
            );
            for (group_index, operation) in [
                lasercraft::material_context::VectorOperation::Score,
                lasercraft::material_context::VectorOperation::Fill,
                lasercraft::material_context::VectorOperation::Cut,
            ]
            .into_iter()
            .enumerate()
            {
                let choice = self
                    .material
                    .choices
                    .iter()
                    .find(|c| c.operation == operation);
                let chosen = self.material.operation_chosen(operation);
                let group_target = &navigation.groups[group_index];
                let mut group = div()
                    .id(SharedString::from(format!(
                        "material-operation-{group_index}"
                    )))
                    .anchor_scroll(Some(group_target.anchor.clone()))
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .track_focus(&group_target.focus)
                            .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(operation.label()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(if chosen {
                                        palette().success_text
                                    } else {
                                        palette().text_muted
                                    }))
                                    .child(if chosen { "Chosen" } else { "Required" }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette().text_muted))
                            .child(format!(
                                "Current: {}",
                                material_ui::current_settings(&self.document, operation)
                            )),
                    );
                let mut available = false;
                for (index, row) in self
                    .material
                    .recipes
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| self.material.row_operation(row) == Some(operation))
                {
                    available = true;
                    let selected = choice.is_some_and(|c| {
                        Some(c.variant_id) == row["id"].as_i64()
                            && serde_json::to_value(&c.recipe_key).ok().as_ref()
                                == Some(&row["key"])
                    });
                    let label = material_ui::variant_label(row);
                    let row = div()
                        .id(SharedString::from(format!("material-variant-{index}")))
                        .track_focus(&navigation.recipes[index].focus)
                        .anchor_scroll(Some(navigation.recipes[index].anchor.clone()))
                        .tab_stop(true)
                        .focus_visible(|s| {
                            s.bg(rgb(palette().accent_soft))
                                .border_color(rgb(palette().accent))
                        })
                        .border_1()
                        .rounded(px(5.))
                        .border_color(rgb(if selected {
                            palette().success
                        } else {
                            palette().divider
                        }))
                        .px(px(10.))
                        .py(px(8.))
                        .child(label)
                        .when(interactive, |d| {
                            d.cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.material.stage_global(index) {
                                        this.material_preview(cx);
                                    }
                                    cx.notify();
                                }))
                        });
                    group = group.child(self.starred_variant(index, row, cx));
                }
                if !available {
                    group = group.child(div().text_color(rgb(palette().text_muted)).child(
                        if choice.is_some() {
                            "Setting selected on another page"
                        } else {
                            "No matching setting on this page"
                        },
                    ));
                }
                details = details.child(group);
            }
            if self.material.recipe_total > 20 {
                details = details.child(
                    div()
                        .flex()
                        .gap(px(16.))
                        .child(
                            div()
                                .id("recipe-prev")
                                .focusable()
                                .tab_stop(true)
                                .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                                .cursor_pointer()
                                .child("Previous settings")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.material_recipe_page(false, cx);
                                })),
                        )
                        .child(
                            div()
                                .id("recipe-next")
                                .focusable()
                                .tab_stop(true)
                                .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                                .cursor_pointer()
                                .child("Next settings")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.material_recipe_page(true, cx);
                                })),
                        ),
                );
            }
        }
        if self.material.material_id.is_some() && self.material.choices.is_empty() {
            // The automatically selected settings, so they can be starred too.
            for (label, index) in self.material.default_variants() {
                let row = div()
                    .px(px(10.))
                    .py(px(6.))
                    .border_1()
                    .rounded(px(5.))
                    .border_color(rgb(palette().divider))
                    .text_size(px(12.))
                    .child(format!(
                        "{label}: {}",
                        material_ui::variant_label(&self.material.recipes[index])
                    ));
                details = details.child(self.starred_variant(index, row, cx));
            }
        }
        if self.material.material_id.is_some() {
            let precautions = self
                .material
                .preview
                .as_ref()
                .filter(|preview| {
                    preview["context"]["material"]["id"].as_i64() == self.material.material_id
                })
                .and_then(|preview| {
                    serde_json::from_value::<Vec<lasercraft::material_context::PrecautionCode>>(
                        preview["context"]["precaution_codes"].clone(),
                    )
                    .ok()
                });
            let mut cards = div().flex().flex_wrap().gap(px(8.));
            if let Some(codes) = precautions {
                for code in codes {
                    let (title, description) = material_ui::precaution_label(code);
                    cards = cards.child(
                        div()
                            .w(px(
                                ((width - navigation_width - list_width - 84.) / 2.).max(150.)
                            ))
                            .min_h(px(110.))
                            .p(px(14.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette().divider))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(palette().text_muted))
                                    .child(description),
                            ),
                    );
                }
            } else {
                cards = cards.child(
                    div()
                        .text_color(rgb(palette().text_muted))
                        .child("Material precautions unavailable."),
                );
            }
            details = details
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Precautions"),
                )
                .child(cards);
        } else {
            details = details.child(comparison_panel);
        }
        let error = if !self.material.opening && self.material.origin.is_some() && !current {
            "Document or selection changed; close and reopen Material"
        } else {
            &self.material.message
        };
        let footer = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .pt(px(8.))
            .child(
                div()
                    .id("material-apply")
                    .debug_selector(|| "material-apply".into())
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|s| s.border_color(rgb(palette().accent)))
                    .border_1()
                    .border_color(rgb(if can_apply {
                        palette().primary
                    } else {
                        palette().track
                    }))
                    .rounded(px(7.))
                    .px(px(24.))
                    .py(px(10.))
                    .bg(rgb(if can_apply {
                        palette().primary
                    } else {
                        palette().track
                    }))
                    .text_color(rgb(palette().on_accent))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if self.material.applying {
                        "Applying…"
                    } else if self.material.busy && !self.material.opening {
                        "Checking…"
                    } else {
                        "Apply"
                    })
                    .when(can_apply, |d| {
                        d.cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.apply_canvas_material(cx)))
                    }),
            )
            .child(
                div()
                    .id("material-cancel")
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                    .px(px(16.))
                    .py(px(10.))
                    .text_size(px(12.))
                    .text_color(rgb(palette().text_muted))
                    .child("Cancel")
                    .when(!self.material.applying, |d| {
                        d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                            this.material.close();
                            cx.notify();
                        }))
                    }),
            );
        let illustration_size = ((width - navigation_width - list_width) * 0.34).clamp(130., 240.);
        let summary_row = div()
            .flex()
            .flex_shrink_0()
            .gap(px(16.))
            .child(self.material_photograph(
                illustration_size,
                self.material.material_id.and_then(|id| {
                    self.material
                        .materials
                        .iter()
                        .find(|row| row["id"].as_i64() == Some(id))
                }),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .when(self.material.material_id.is_some(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(palette().text_muted))
                                        .child("Reference processing mode"),
                                )
                                .child(div().text_size(px(11.)).child("Lasering on flat surface")),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(palette().text_muted))
                            .child(description),
                    )
                    .child(footer)
                    .when_some(
                        material_ui::changes(self.material.preview.as_ref()),
                        |d, changes| {
                            d.child(
                                div()
                                    .id("material-changes")
                                    .debug_selector(|| "material-changes".into())
                                    .text_size(px(12.))
                                    .child(changes),
                            )
                        },
                    )
                    .when_some(self.material.choice_status(current), |d, status| {
                        d.child(
                            div()
                                .id("material-required-settings")
                                .text_size(px(11.))
                                .text_color(rgb(palette().text_muted))
                                .child(status)
                                .when_some(
                                    required_target.filter(|_| {
                                        interactive
                                            && !self.material.choices.is_empty()
                                            && !self.material.apply_on_preview
                                            && !self.material.busy
                                    }),
                                    |d, (operation, focus, anchor)| {
                                        d.focusable()
                                            .tab_stop(true)
                                            .cursor_pointer()
                                            .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                                            .child(
                                                div()
                                                    .text_color(rgb(palette().success_text))
                                                    .child(format!(
                                                        "Choose {} settings ↓",
                                                        operation.label()
                                                    )),
                                            )
                                            .on_click(cx.listener(move |_, _, window, cx| {
                                                anchor.scroll_to(window, cx);
                                                focus.focus(window, cx);
                                                cx.notify();
                                            }))
                                    },
                                ),
                        )
                    }),
            );
        let mut summary = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(8.))
            .child(summary_row);
        if let Some(preview) = &self.material.preview {
            for (key, label) in [("score", "Score"), ("fill", "Engrave"), ("cut", "Cut")] {
                let origin = &preview["context"]["defaults"][key]["origin"]["kind"];
                if origin == "custom" || origin == "software_default" {
                    summary = summary.child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette().text_muted))
                            .child(format!(
                                "{label}: no xTool preset; current settings retained."
                            )),
                    );
                }
            }
        }
        if !error.is_empty() {
            summary = summary.child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(palette().danger))
                    .child(error.to_owned()),
            );
        }
        let search_focus = self
            .material_search_input
            .as_ref()
            .unwrap()
            .read(cx)
            .focus_handle(cx);
        let mut categories = div().id("material-categories").flex_shrink_0().child(
            div()
                .id("material-category-all")
                .focusable()
                .tab_stop(true)
                .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                .h(px(40.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .when(
                    !self.material.recent && self.material.category_code.is_none(),
                    |d| d.bg(rgb(palette().window)),
                )
                .font_weight(FontWeight::SEMIBOLD)
                .child("All materials")
                .when(interactive, |d| {
                    d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                        this.material.select_category(None, None);
                        this.material.expanded_category = None;
                        this.material_search(cx);
                    }))
                }),
        );
        for category in &self.material.categories {
            let Some(code) = category["code"].as_str() else {
                continue;
            };
            let label = category["label"].as_str().unwrap_or(code).to_owned();
            let expanded = self.material.expanded_category.as_deref() == Some(code);
            let selected = self.material.category_code.as_deref() == Some(code);
            let children = category["subcategories"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let category_code = code.to_owned();
            categories = categories.child(
                div()
                    .id(SharedString::from(format!("material-category-{code}")))
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                    .h(px(40.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(5.))
                    .when(selected, |d| d.bg(rgb(palette().window)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .when(!children.is_empty(), |d| {
                        d.child(if expanded { "⌄" } else { "›" })
                    })
                    .when(interactive, |d| {
                        d.cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.material.expanded_category = if expanded {
                                    None
                                } else {
                                    Some(category_code.clone())
                                };
                                this.material
                                    .select_category(Some(category_code.clone()), None);
                                this.material_search(cx);
                            }))
                    }),
            );
            if expanded {
                for subtype in children {
                    let Some(subcode) = subtype["code"].as_str() else {
                        continue;
                    };
                    let label = subtype["label"].as_str().unwrap_or(subcode).to_owned();
                    let selected =
                        selected && self.material.subcategory_code.as_deref() == Some(subcode);
                    let category_code = code.to_owned();
                    let subcategory_code = subcode.to_owned();
                    categories = categories.child(
                        div()
                            .id(SharedString::from(format!(
                                "material-subcategory-{code}-{subcode}"
                            )))
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                            .h(px(36.))
                            .pl(px(26.))
                            .pr(px(8.))
                            .flex()
                            .items_center()
                            .rounded(px(5.))
                            .when(selected, |d| {
                                d.bg(rgb(palette().success_soft))
                                    .text_color(rgb(palette().success_text))
                            })
                            .child(div().min_w_0().truncate().child(label))
                            .when(interactive, |d| {
                                d.cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.material.select_category(
                                            Some(category_code.clone()),
                                            Some(subcategory_code.clone()),
                                        );
                                        this.material_search(cx);
                                    }))
                            }),
                    );
                }
            }
        }
        let body = div()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .cursor(CursorStyle::Arrow)
            .w(px(width))
            .h(px(height))
            .bg(rgb(palette().panel))
            .rounded(px(12.))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(13.))
                    .h(px(56.))
                    .flex_shrink_0()
                    .px(px(24.))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .border_b_1()
                    .border_color(rgb(palette().divider))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Material"),
                    )
                    .child(
                        div()
                            .id("material-search-field")
                            .when(interactive, |d| {
                                d.cursor_text()
                                    .on_click(cx.listener(move |_, _, window, cx| {
                                        search_focus.focus(window, cx)
                                    }))
                            })
                            .w(px((width * 0.37).min(482.)))
                            .h(px(32.))
                            .rounded(px(5.))
                            .bg(rgb(palette().window))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(icon(Icon::Search, palette().text_muted))
                            .child(
                                div().flex_1().child(Input::new(
                                    self.material_search_input.as_ref().unwrap(),
                                )),
                            ),
                    )
                    .child(self.unavailable_material_control(
                        "Filter",
                        "Material filters are not yet available",
                        cx,
                    ))
                    .child(div().flex_1())
                    .child(self.unavailable_material_control(
                        "Add Material",
                        "Custom materials are not yet available",
                        cx,
                    ))
                    .child(self.unavailable_material_control(
                        "Help",
                        "Material help is not yet available",
                        cx,
                    ))
                    .child(
                        div()
                            .id("material-close")
                            .focusable()
                            .tab_stop(true)
                            .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                            .p(px(8.))
                            .child(icon(Icon::Close, palette().text))
                            .when(!self.material.applying, |d| {
                                d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                    this.material.close();
                                    cx.notify();
                                }))
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .text_size(px(13.))
                    .child(
                        div()
                            .id("material-navigation")
                            .overflow_y_scroll()
                            .w(px(navigation_width))
                            .flex_shrink_0()
                            .px(px(16.))
                            .py(px(12.))
                            .border_r_1()
                            .border_color(rgb(palette().divider))
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(
                                div()
                                    .id("material-recent")
                                    .focusable()
                                    .tab_stop(true)
                                    .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                                    .cursor_pointer()
                                    .child("Recent")
                                    .when(self.material.recent, |d| {
                                        d.bg(rgb(palette().accent_soft))
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.material.recent = true;
                                        this.material.user_view = None;
                                        this.material.category_code = None;
                                        this.material.subcategory_code = None;
                                        this.material.material_offset = 0;
                                        this.material_search(cx);
                                    })),
                            )
                            .children([(false, "My materials"), (true, "Favourites")].map(
                                |(favourites, label)| {
                                    let id = if favourites {
                                        "material-favourites"
                                    } else {
                                        "material-my-recipes"
                                    };
                                    div()
                                        .id(id)
                                        .debug_selector(move || id.into())
                                        .focusable()
                                        .tab_stop(true)
                                        .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                                        .child(label)
                                        .when(self.material.user_view == Some(favourites), |d| {
                                            d.bg(rgb(palette().accent_soft))
                                        })
                                        .when(interactive, |d| {
                                            d.cursor_pointer().on_click(cx.listener(
                                                move |this, _, _, cx| {
                                                    this.show_user_recipes(favourites, cx)
                                                },
                                            ))
                                        })
                                },
                            ))
                            .child(categories)
                            .child(
                                div()
                                    .id("material-online-library")
                                    .focusable()
                                    .tab_stop(true)
                                    .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                                    .text_size(px(12.))
                                    .cursor_pointer()
                                    .child("More xTool materials ↗")
                                    .on_click(|_, _, cx| {
                                        cx.open_url("https://www.atomm.com/easyset")
                                    }),
                            )
                            .child(
                                div()
                                    .id("material-refresh-online")
                                    .focusable()
                                    .tab_stop(true)
                                    .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                                    .text_size(px(12.))
                                    .cursor_pointer()
                                    .child("Browse online")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.material.recent = false;
                                        this.material.user_view = None;
                                        this.material.material_offset = 0;
                                        this.material_search(cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette().text_muted))
                                    .whitespace_normal()
                                    .child(
                                        self.material_download_status
                                            .as_ref()
                                            .map(|s| s.message.clone())
                                            .unwrap_or_default(),
                                    ),
                            )
                            .child(self.retry_material_images(cx))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette().text_muted))
                                    .child(if self.material.digest.is_some() {
                                        "Recent materials available offline"
                                    } else {
                                        "Select a material to save it in Recent"
                                    }),
                            )
                            .child(
                                div()
                                    .id("material-open-cache")
                                    .focusable()
                                    .tab_stop(true)
                                    .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                                    .text_size(px(12.))
                                    .border_1()
                                    .border_color(rgb(palette().divider))
                                    .rounded(px(5.))
                                    .px(px(6.))
                                    .py(px(8.))
                                    .child("Import library…")
                                    .when(interactive, |d| {
                                        d.cursor_pointer().on_click(cx.listener(
                                            |this, _, _, cx| this.material_open_cache(cx),
                                        ))
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .w(px(list_width))
                            .flex_shrink_0()
                            .border_r_1()
                            .border_color(rgb(palette().divider))
                            .p(px(16.))
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(self.unavailable_material_control(
                                        "Grid",
                                        "Material grid view is not yet available",
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .rounded(px(4.))
                                            .bg(rgb(palette().window))
                                            .px(px(8.))
                                            .py(px(7.))
                                            .child(icon(Icon::List, palette().text)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("material-list")
                                    .flex_1()
                                    .min_h(px(0.))
                                    .overflow_y_scroll()
                                    .child(if self.material.user_view.is_some() {
                                        self.user_recipe_list(interactive, cx)
                                    } else {
                                        list
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .text_size(px(12.))
                                    .child(
                                        div()
                                            .id("material-prev")
                                            .focusable()
                                            .tab_stop(true)
                                            .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                                            .text_color(rgb(
                                                if interactive && self.material.material_offset > 0
                                                {
                                                    palette().text
                                                } else {
                                                    palette().text_faint
                                                },
                                            ))
                                            .child("Previous")
                                            .when(
                                                interactive && self.material.material_offset > 0,
                                                |d| {
                                                    d.cursor_pointer().on_click(cx.listener(
                                                        |this, _, _, cx| {
                                                            this.material.material_offset = this
                                                                .material
                                                                .material_offset
                                                                .saturating_sub(20);
                                                            this.material_search(cx);
                                                        },
                                                    ))
                                                },
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("material-next")
                                            .focusable()
                                            .tab_stop(true)
                                            .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                                            .text_color(rgb(
                                                if interactive
                                                    && self.material.material_offset + 20
                                                        < self.material.material_total
                                                {
                                                    palette().text
                                                } else {
                                                    palette().text_faint
                                                },
                                            ))
                                            .child("Next")
                                            .when(
                                                interactive
                                                    && self.material.material_offset + 20
                                                        < self.material.material_total,
                                                |d| {
                                                    d.cursor_pointer().on_click(cx.listener(
                                                        |this, _, _, cx| {
                                                            this.material.material_offset += 20;
                                                            this.material_search(cx);
                                                        },
                                                    ))
                                                },
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .p(px(24.))
                            .flex()
                            .flex_col()
                            .gap(px(18.))
                            .child(summary)
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_h(px(0.))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .id("material-details")
                                            .size_full()
                                            .overflow_y_scroll()
                                            .track_scroll(&navigation.scroll)
                                            .pr(px(12.))
                                            .child(details),
                                    )
                                    .child(
                                        Scrollbar::vertical(&navigation.scroll)
                                            .mode(ScrollbarMode::Always),
                                    ),
                            ),
                    ),
            );
        div()
            .occlude()
            .cursor(CursorStyle::Arrow)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x11182766))
            .child(body)
    }
    pub(super) fn material_recipe_page(&mut self, next: bool, cx: &mut Context<Self>) {
        if self.material.applying {
            return;
        }
        if let Some(id) = self.material.material_id {
            if next && self.material.recipe_offset + 20 < self.material.recipe_total {
                self.material.recipe_offset += 20;
            } else if !next {
                self.material.recipe_offset = self.material.recipe_offset.saturating_sub(20);
            } else {
                return;
            }
            self.material_request(
                "material_recipes",
                json!({"material_id":id,"offset":self.material.recipe_offset,"limit":20}),
                RequestKind::Recipes,
                cx,
            );
        }
    }
}
