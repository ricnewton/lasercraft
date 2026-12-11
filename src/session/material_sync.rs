//! Shared lazy public-material browsing. Network I/O never holds the session lock.
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MaterialDownloadStatus {
    pub running: bool,
    pub message: String,
}
impl SessionHandle {
    /// Application sessions browse online; fixture-only sessions keep deterministic local reads.
    pub(super) fn material_browser_request(&self, request: &CommandRequest) -> Option<LiveReply> {
        if !matches!(
            request.command,
            Command::SearchMaterials(_) | Command::MaterialRecipes(_)
        ) || !self.state().library.online_materials
        {
            return None;
        }
        let result = self.browse_materials(request);
        Some(automation::live_reply(result, self.metadata()))
    }
    /// Cancel only the current provider call; future valid requests remain admitted.
    /// Publication already admitted under Session lock may finish before this returns.
    pub fn cancel_material_browse(&self) -> bool {
        let _state = self.state.lock();
        self.work.material.cancel_claim()
    }
    fn with_material_provider<T>(
        &self,
        fetch: impl FnOnce(
            &dyn crate::material_provider::MaterialProvider,
            &crate::material_provider::MaterialCancellation,
        ) -> Result<T, String>,
        publish: impl FnOnce(&mut SessionState, Result<T, String>) -> Result<Value, ActionError>,
    ) -> Result<Value, ActionError> {
        let (provider, claim, digest) = {
            let mut state = self.state.lock();
            let provider = state.library.material_provider.clone().ok_or_else(|| {
                ActionError::new(
                    "network_services_disabled",
                    "No material provider configured",
                )
            })?;
            let claim = self.work.material.claim().map_err(material_refusal)?;
            let digest = state
                .document
                .controller
                .material_catalogue()
                .map(|(_, d)| d.to_owned());
            state.library.material_download.running = true;
            (provider, claim, digest)
        };
        // Provider callbacks never run under Session or admission locks.
        let fetched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            fetch(
                provider.as_ref(),
                &crate::material_provider::MaterialCancellation(claim.cancel.clone()),
            )
        }));
        if fetched.is_err() {
            claim.service().fail(SessionWorkError::ProviderPanicked);
        }
        let mut state = self.state.lock();
        state.library.material_download.running = false;
        let fetched = fetched.map_err(|_| {
            ActionError::new("material_provider_panicked", "Material provider failed")
        })?;
        // Checked under the session lock: a cancel or close cannot overtake it
        // and then permit a later cache publication.
        claim.check().map_err(material_refusal)?;
        if state
            .document
            .controller
            .material_catalogue()
            .map(|(_, d)| d.to_owned())
            != digest
        {
            return Err(ActionError::new(
                "material_catalogue_changed",
                "Catalogue changed while material request was pending",
            ));
        }
        // Last admission observation and persistence/publication share this lock.
        // Already-admitted storage can block; cancellation promises no rollback.
        publish(&mut state, fetched)
    }
    fn browse_materials(&self, request: &CommandRequest) -> Result<Value, ActionError> {
        if request.discard_document_id.is_some() {
            return Err(ActionError::new(
                "invalid_arguments",
                "Material browsing does not discard documents",
            ));
        }
        if let Command::SearchMaterials(args) = &request.command {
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
            if args.recent {
                return self.recent_material_page(request, None);
            }
            if !args.offset.is_multiple_of(args.limit) {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Online material offset must align with page limit; Recent supports arbitrary offsets",
                ));
            }
            if args.device_code.is_some()
                || args.head_code.is_some()
                || args.laser_source_code.is_some()
                || args.laser_power_code.is_some()
                || args.processing_mode.is_some()
                || args.processing_type.is_some()
            {
                return Err(ActionError::new(
                    "unsupported_filter",
                    "Online browsing uses M1 Ultra 20 W planar materials; use Recent for recipe filters",
                ));
            }
            self.with_material_provider(
                |provider, cancel| {
                    crate::material_download::fetch_page_with_provider(
                        provider,
                        cancel,
                        &args.query,
                        args.category_code.as_deref(),
                        args.subcategory_code.as_deref(),
                        args.offset,
                        args.limit,
                    )
                },
                |state, result| match result {
                    Ok(mut page) => {
                        page["snapshot_sha256"] = json!(
                            state
                                .document
                                .controller
                                .material_catalogue()
                                .map(|(_, d)| d)
                        );
                        page["source"] = json!("online");
                        state.library.material_download.message =
                            "Online xTool materials · viewed materials saved in Recent".into();
                        Ok(page)
                    }
                    Err(error) => Self::recent_material_page_locked(state, request, Some(error)),
                },
            )
        } else if let Command::MaterialRecipes(args) = &request.command {
            if args.material_id < 0 || args.offset > 100_000 || args.limit == 0 || args.limit > 20 {
                return Err(ActionError::new(
                    "invalid_arguments",
                    "Invalid bounded recipe request",
                ));
            }
            // Cached details keep the existing offline path; inspection, touch
            // and result projection are one synchronous Session transaction.
            {
                let mut state = self.state.lock();
                let cached =
                    state
                        .document
                        .controller
                        .material_catalogue()
                        .and_then(|(catalogue, _)| {
                            catalogue.material(args.material_id).map(|record| {
                                let mut single = catalogue.clone();
                                single.materials = vec![record.clone()];
                                single.provenance.material_count = 1;
                                single.provenance.recipe_count = catalogue
                                    .variants(args.material_id)
                                    .map_or(0, |rows| rows.len());
                                single
                            })
                        });
                if let Some(catalogue) = cached {
                    return Self::publish_material_detail(&mut state, request, catalogue);
                }
            }
            self.with_material_provider(
                |provider, cancel| crate::material_download::fetch_material_with_provider(provider, cancel, args.material_id),
                |state, result| {
                    let catalogue = result.map_err(|e| ActionError::new("material_unavailable", format!("Material details unavailable; choose a Recent material or retry online. {e}")))?;
                    Self::publish_material_detail(state, request, catalogue)
                },
            )
        } else {
            Err(ActionError::new(
                "unknown_action",
                "Unknown material action",
            ))
        }
    }
    fn publish_material_detail(
        state: &mut SessionState,
        request: &CommandRequest,
        catalogue: crate::material_catalogue::Catalogue,
    ) -> Result<Value, ActionError> {
        state
            .document
            .controller
            .install_downloaded_catalogue(catalogue)
            .map_err(|e| ActionError::new("catalogue_error", e.to_string()))?;
        let mut result = state.execute(request.clone())?;
        result["source"] = json!("recent");
        Ok(result)
    }
    fn recent_material_page(
        &self,
        request: &CommandRequest,
        online_error: Option<String>,
    ) -> Result<Value, ActionError> {
        let mut state = self.state.lock();
        Self::recent_material_page_locked(&mut state, request, online_error)
    }
    fn recent_material_page_locked(
        state: &mut SessionState,
        request: &CommandRequest,
        online_error: Option<String>,
    ) -> Result<Value, ActionError> {
        let mut page = if state.document.controller.material_catalogue().is_some() {
            let mut recent = request.clone();
            // Online failure fallback retains the original recent=false flag;
            // this helper always serves the local Recent view.
            if let Command::SearchMaterials(args) = &mut recent.command {
                args.recent = true;
            }
            state.execute(recent)?
        } else {
            let (offset, limit) = match &request.command {
                Command::SearchMaterials(args) => (args.offset, args.limit),
                _ => (0, 0),
            };
            json!({"snapshot_sha256":null,"total":0,"offset":offset,
                "limit":limit,"materials":[],"categories":[]})
        };
        page["source"] = json!("recent");
        let message = match online_error {
            Some(error) => {
                page["online_error"] = json!(error);
                "Offline · showing Recent materials. Browse online to retry.".into()
            }
            None => "Recent materials · available offline".into(),
        };
        page["message"] = json!(message);
        state.library.material_download.message = message;
        Ok(page)
    }
}

fn material_refusal(refusal: work::Refusal) -> ActionError {
    match refusal {
        work::Refusal::Closed => {
            ActionError::new("session_work_closed", "Material provider service closed")
        }
        work::Refusal::Busy => {
            ActionError::new("material_browser_busy", "Material request in progress")
        }
        work::Refusal::Cancelled => {
            ActionError::new("material_request_cancelled", "Material request cancelled")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(action: &str, arguments: Value) -> CommandRequest {
        CommandRequest {
            command: crate::command::Command::parse(action, arguments).unwrap(),
            expected_document_id: None,
            expected_revision: None,
            discard_document_id: None,
        }
    }
    #[test]
    fn recent_and_cached_details_work_without_network_and_do_not_edit_document() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let mut catalogue: crate::material_catalogue::Catalogue = serde_json::from_str(
            include_str!("../../tests/fixtures/material-context/birch1137.json"),
        )
        .unwrap();
        catalogue.provenance.material_count = catalogue.materials.len();
        catalogue.provenance.recipe_count = catalogue.variants(1137).unwrap().len();
        let before = {
            let mut state = handle.state.lock();
            state
                .document
                .controller
                .install_downloaded_catalogue(catalogue)
                .unwrap();
            state.library.online_materials = true;
            serde_json::to_value(state.document.controller.document()).unwrap()
        };
        // No provider is configured: an accidental online request must refuse.
        let page = handle.request(request(
            "search_materials",
            json!({"recent":true,"limit":20}),
        ));
        assert!(page.ok, "{:?}", page.error);
        assert_eq!(page.result.unwrap()["source"], "recent");
        let details = handle.request(request(
            "material_recipes",
            json!({"material_id":1137,"limit":20}),
        ));
        assert!(details.ok, "{:?}", details.error);
        assert_eq!(details.result.unwrap()["source"], "recent");
        let state = handle.state.lock();
        assert_eq!(
            serde_json::to_value(state.document.controller.document()).unwrap(),
            before
        );
    }
    #[test]
    fn recent_search_orders_before_pagination_and_touch_survives_restart() {
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/storage-tests")
            .join(format!(
                "recent-page-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        let path = directory.join("library.sqlite3");
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        {
            let mut state = handle.state.lock();
            state.library.online_materials = true;
            state
                .document
                .controller
                .use_application_storage(path.clone())
                .unwrap();
            for id in [9, 3, 7] {
                let mut catalogue: crate::material_catalogue::Catalogue = serde_json::from_str(
                    include_str!("../../tests/fixtures/material-context/birch1137.json"),
                )
                .unwrap();
                catalogue.materials[0].id = id;
                catalogue.materials[0].raw_detail["id"] = json!(id);
                catalogue.materials[0].raw_list["id"] = json!(id);
                catalogue.provenance.material_count = 1;
                catalogue.provenance.recipe_count = catalogue.variants(id).unwrap().len();
                state
                    .document
                    .controller
                    .install_downloaded_catalogue(catalogue)
                    .unwrap();
            }
        }
        let page = handle.request(request(
            "search_materials",
            json!({"recent":true,"offset":1,"limit":1}),
        ));
        assert!(page.ok, "{:?}", page.error);
        assert_eq!(page.result.unwrap()["materials"][0]["id"], 3);
        let detail = handle.request(request(
            "material_recipes",
            json!({"material_id":9,"limit":20}),
        ));
        assert!(detail.ok, "{:?}", detail.error);
        let restarted_owner = crate::session::SessionOwner::new().unwrap();
        let restarted = restarted_owner.client();
        {
            let mut state = restarted.state.lock();
            state.library.online_materials = true;
            state
                .document
                .controller
                .use_application_storage(path)
                .unwrap();
        }
        let page = restarted.request(request(
            "search_materials",
            json!({"recent":true,"limit":1}),
        ));
        assert!(page.ok, "{:?}", page.error);
        assert_eq!(page.result.unwrap()["materials"][0]["id"], 9);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn recent_search_after_large_catalogue_load_orders_all_matches_before_paging() {
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/storage-tests")
            .join(format!("recent-large-{:032x}", rand::random::<u128>()));
        std::fs::create_dir_all(&directory).unwrap();
        let handle_owner =
            crate::session::SessionOwner::new_with_dependencies(SessionDependencies {
                device: crate::device::DeviceOwner::new(None),
                fonts: std::sync::Arc::new(
                    crate::text::FontRegistry::from_faces(vec![crate::text::FontFaceInput {
                        bytes: include_bytes!("../../crates/model/assets/fonts/Lato-Regular.ttf")
                            .to_vec(),
                        face_index: 0,
                    }])
                    .unwrap(),
                ),
                network_services: NetworkServices::Disabled,
            })
            .unwrap();
        let handle = handle_owner.client();
        let mut catalogue: crate::material_catalogue::Catalogue = serde_json::from_str(
            include_str!("../../tests/fixtures/material-context/birch1137.json"),
        )
        .unwrap();
        let record = catalogue.materials[0].clone();
        catalogue.materials = (1..=60)
            .map(|id| {
                let mut item = record.clone();
                item.id = id;
                item.raw_detail["id"] = json!(id);
                item.raw_list["id"] = json!(id);
                item
            })
            .collect();
        catalogue.provenance.material_count = 60;
        catalogue.provenance.recipe_count = 600;
        let cache = directory.join("large.json");
        crate::material_catalogue::CatalogueCache::new(cache.clone())
            .replace(&catalogue)
            .unwrap();
        {
            let mut state = handle.state.lock();
            state
                .document
                .controller
                .use_application_storage(directory.join("library.sqlite3"))
                .unwrap();
            let mut recent = catalogue.clone();
            recent.materials = vec![catalogue.materials[59].clone()];
            recent.provenance.material_count = 1;
            recent.provenance.recipe_count = 10;
            state
                .document
                .controller
                .install_downloaded_catalogue(recent)
                .unwrap();
            // Only recent=true requests below: this selects the actual application
            // browsing path without calling a network provider.
            state.library.online_materials = true;
        }
        let loaded = handle.request(request("load_material_catalogue", json!({"path":cache})));
        assert!(loaded.ok, "{loaded:?}");
        let before = handle.document();
        let metadata = handle.metadata();
        for online_materials in [true, false] {
            handle.state.lock().library.online_materials = online_materials;
            for (offset, expected) in [
                (0, vec![60, 1, 2, 3, 4, 5, 6, 7, 8, 9]),
                (50, (50..=59).collect()),
            ] {
                let reply = handle.request(request(
                    "search_materials",
                    json!({"recent":true,"offset":offset,"limit":10}),
                ));
                assert!(reply.ok, "{reply:?}");
                let page = reply.result.unwrap();
                assert_eq!(page["total"], 60);
                let ids: Vec<i64> = page["materials"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v["id"].as_i64().unwrap())
                    .collect();
                assert_eq!(ids, expected, "offset {offset}");
                assert_eq!(handle.document(), before);
                assert_eq!(handle.metadata(), metadata);
            }
            let filtered = handle.request(request(
                "search_materials",
                json!({"recent":true,"query":"60","limit":10}),
            ));
            assert!(filtered.ok, "{filtered:?}");
            let page = filtered.result.unwrap();
            assert_eq!(page["total"], 1);
            assert_eq!(page["materials"].as_array().unwrap().len(), 1);
            assert_eq!(page["materials"][0]["id"], 60);
            assert_eq!(handle.document(), before);
            assert_eq!(handle.metadata(), metadata);
        }
        // Online errors enter this same helper with the original recent=false
        // request. Exercise the fallback without invoking a network provider.
        let fallback = handle
            .recent_material_page(
                &request("search_materials", json!({"recent":false,"limit":10})),
                Some("injected provider failure".into()),
            )
            .unwrap();
        assert_eq!(fallback["source"], "recent");
        assert_eq!(fallback["online_error"], "injected provider failure");
        assert_eq!(fallback["materials"][0]["id"], 60);
        assert_eq!(handle.document(), before);
        assert_eq!(handle.metadata(), metadata);
        // The ordinary local search retains catalogue order.
        let ordinary = handle.request(request(
            "search_materials",
            json!({"recent":false,"limit":1}),
        ));
        assert!(ordinary.ok, "{ordinary:?}");
        assert_eq!(ordinary.result.unwrap()["materials"][0]["id"], 1);
        handle_owner
            .shutdown(crate::session::SHUTDOWN_LIMIT)
            .unwrap();
    }

    #[test]
    fn empty_recent_is_a_successful_empty_page() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        handle.state.lock().library.online_materials = true;
        let reply = handle.request(request(
            "search_materials",
            json!({"recent":true,"limit":20}),
        ));
        assert!(reply.ok);
        assert_eq!(reply.result.unwrap()["total"], 0);
    }
}
