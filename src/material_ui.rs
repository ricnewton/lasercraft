pub use lasercraft_ui_model::material::*;

#[cfg(test)]
use lasercraft::material_catalogue::RecipeKey;
#[cfg(test)]
use lasercraft::model::MaterialAssignment;
use lasercraft::session::CommandRequest;
use serde_json::Value;

/// The guarded command for a material request made from `MaterialOrigin`.
pub trait OriginRequest {
    /// `arguments` always come from a serialized `ApplyCanvasMaterial`.
    fn request(&self, action: &str, arguments: Value) -> CommandRequest;
}

impl OriginRequest for MaterialOrigin {
    fn request(&self, action: &str, arguments: Value) -> CommandRequest {
        CommandRequest {
            command: lasercraft::command::Command::parse(action, arguments)
                .expect("serialized canvas material arguments parse"),
            expected_document_id: Some(self.document_id.clone()),
            expected_revision: Some(self.revision),
            discard_document_id: None,
        }
    }
}

#[cfg(test)]
fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("unknown")
}

#[cfg(test)]
fn machine(code: &str) -> String {
    match code {
        "ZH009" => "M1 Ultra".into(),
        other => format!("Device {other}"),
    }
}
#[cfg(test)]
fn head(code: &str) -> String {
    match code {
        "LASER" => "Laser".into(),
        other => format!("Head {other}"),
    }
}
#[cfg(test)]
fn mode(code: &str) -> String {
    match code {
        "VECTOR_CUTTING" => "Cut".into(),
        "VECTOR_ENGRAVING" => "Score".into(),
        "FILL_VECTOR_ENGRAVING" => "Engrave".into(),
        other => format!("Process {other}"),
    }
}
#[cfg(test)]
fn source(code: Option<&str>) -> String {
    match code {
        Some("blue") => "Blue laser".into(),
        Some("infrared") => "Infrared laser".into(),
        Some(other) => format!("Source {other}"),
        None => "Source unspecified".into(),
    }
}
#[cfg(test)]
fn surface(code: &str) -> String {
    match code {
        "LASER_PLANE" => "Flat surface".into(),
        "RELIEF_PROCESS" => "Relief process".into(),
        other => format!("Mode {other}"),
    }
}
#[cfg(test)]
fn plan(code: Option<&str>) -> String {
    code.map_or_else(|| "No plan type".into(), |code| format!("Plan {code}"))
}
#[cfg(test)]
fn key_context(key: &RecipeKey, variant_id: i64) -> String {
    let thickness = serde_json::to_value(&key.thickness).unwrap_or(Value::Null);
    format!(
        "#{variant_id} · {} · {} · {} W · {} · {} · {} · {} · {}",
        machine(&key.device_code),
        head(&key.head_code),
        key.laser_power_code,
        source(key.laser_source_code.as_deref()),
        surface(&key.processing_mode),
        mode(&key.processing_type),
        plan(key.plan_type.as_deref()),
        thickness_label(&thickness)
    )
}

#[cfg(test)]
pub fn attribution_lines(entry: &MaterialAssignment, name: Option<&str>) -> (String, String) {
    let material = name.map_or_else(
        || format!("Material {}", entry.recipe_key.material_id),
        |name| format!("{name} (ID {})", entry.recipe_key.material_id),
    );
    (
        format!("{material} · Browse ⌄"),
        key_context(&entry.recipe_key, entry.variant_id),
    )
}
#[cfg(test)]
pub fn recipe_label(row: &Value) -> String {
    let Some(key) = serde_json::from_value::<RecipeKey>(row["key"].clone()).ok() else {
        return "Recipe identity unavailable".into();
    };
    let settings = &row["settings"];
    let support = row["unsupported_reason"].as_str().unwrap_or("Supported");
    let default = if row["is_default"] == true {
        " · source default"
    } else {
        ""
    };
    let settings = if settings.is_null() {
        "Settings unavailable".into()
    } else {
        format!(
            "{}% power · {} mm/s · {} {}",
            settings["power_percent"],
            settings["speed_mm_s"],
            settings["passes"],
            if settings["passes"] == 1 {
                "pass"
            } else {
                "passes"
            }
        )
    };
    format!(
        "{} · {settings}{default} · {support}",
        key_context(&key, row["id"].as_i64().unwrap_or(-1))
    )
}

#[cfg(test)]
pub fn recipe_details(row: &Value) -> String {
    let key = &row["key"];
    let exclusions = row["excluded_by_device_projection"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    format!(
        "Variant {} · source {} · mode {} · process {} · plan {} · excluded {}",
        row["id"],
        text(&key["laser_source_code"]),
        text(&key["processing_mode"]),
        text(&key["processing_type"]),
        text(&key["plan_type"]),
        if exclusions.is_empty() {
            "none"
        } else {
            &exclusions
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft::material_context::{
        ApplyCanvasMaterial, MaterialChoice, MaterialContext, MaterialIdentity, VectorOperation,
    };
    use lasercraft::session::LiveReply;
    use lasercraft::session::SessionMetadata;
    use serde_json::json;

    fn reply(value: Value) -> LiveReply {
        LiveReply {
            ok: true,
            result: Some(value),
            code: None,
            error: None,
            session: SessionMetadata {
                protocol_version: 1,
                session_id: String::new(),
                document_id: String::new(),
                active_sheet_id: 1,
                revision: 0,
                dirty: false,
                can_undo: false,
                can_redo: false,
                units: String::new(),
                path: None,
            },
        }
    }

    fn global_ui() -> MaterialUi {
        let mut ui = MaterialUi::default();
        ui.observe_digest(Some("a".repeat(64)));
        ui.open = true;
        ui.origin = Some(MaterialOrigin {
            document_id: "doc".into(),
            revision: 7,
            selection_epoch: 9,
            context_fingerprint: "b".repeat(64),
        });
        ui.material_id = Some(1137);
        ui.recipes = [("VECTOR_ENGRAVING",1087245),("FILL_VECTOR_ENGRAVING",1087246),("VECTOR_CUTTING",1087248)].into_iter().map(|(kind,id)| json!({"id":id,"key":{"material_id":1137,"device_code":"ZH009","head_code":"LASER","laser_source_code":"blue","laser_power_code":"20","processing_mode":"LASER_PLANE","processing_type":kind,"thickness":{"source_decimal":"3"},"plan_type":null},"settings":null,"unsupported_reason":"legacy executable projection"})).collect();
        ui
    }
    #[test]
    fn category_navigation_combines_search_resets_page_and_clears_on_snapshot_change() {
        let mut ui = global_ui();
        ui.query = "Birch".into();
        ui.material_offset = 40;
        ui.select_category(Some("Wood".into()), Some("PLYWOOD".into()));
        let args = ui.search_arguments();
        assert_eq!(args["query"], "Birch");
        assert_eq!(args["category_code"], "Wood");
        assert_eq!(args["subcategory_code"], "PLYWOOD");
        assert_eq!(args["offset"], 0);
        ui.select_category(Some("Metal".into()), None);
        assert!(ui.search_arguments().get("subcategory_code").is_none());
        ui.select_category(None, Some("PLYWOOD".into()));
        assert!(ui.search_arguments().get("category_code").is_none());
        assert!(ui.search_arguments().get("subcategory_code").is_none());
        ui.select_category(Some("Wood".into()), None);
        ui.observe_digest(Some("c".repeat(64)));
        assert!(ui.category_code.is_none());
        assert!(ui.categories.is_empty());
    }

    #[test]
    fn reopening_retains_material_for_automatic_resolution_without_preview_authority() {
        use lasercraft::material_context::{ProfileOrigin, RecipeProvenance, VectorAssignment};
        let mut ui = global_ui();
        let mut defaults = VectorAssignment::defaults(0);
        for (index, origin) in [
            &mut defaults.score.origin,
            &mut defaults.fill.origin,
            &mut defaults.cut.origin,
        ]
        .into_iter()
        .enumerate()
        {
            *origin = ProfileOrigin::OfficialRecipe {
                provenance: Box::new(RecipeProvenance {
                    recipe_key: serde_json::from_value(ui.recipes[index]["key"].clone()).unwrap(),
                    variant_id: ui.recipes[index]["id"].as_i64().unwrap(),
                    catalogue_snapshot_sha256: "a".repeat(64),
                    source_manifest_sha256: "b".repeat(64),
                    source_detail_sha256: "c".repeat(64),
                    recipe_sha256: "d".repeat(64),
                    excluded_by_device_projection: vec![],
                }),
            };
        }
        let context = MaterialContext {
            material: Some(MaterialIdentity {
                id: 1137,
                name: "Birch".into(),
                category: "Wood".into(),
                catalogue_snapshot_sha256: "a".repeat(64),
                source_manifest_sha256: "b".repeat(64),
                source_detail_sha256: "c".repeat(64),
            }),
            defaults: Some(defaults),
            ..MaterialContext::default()
        };
        ui.restore_context(context.clone());
        assert_eq!(ui.material_id, Some(1137));
        assert_eq!(ui.choice_count(), 0);
        assert_eq!(
            ui.global_arguments().unwrap()["explicit_variants"],
            json!([])
        );
        let mut partial = context.clone();
        partial.defaults.as_mut().unwrap().cut.origin = ProfileOrigin::Custom;
        ui.restore_context(partial);
        assert_eq!(ui.choice_count(), 0);
        assert!(ui.global_arguments().is_some());
        assert!(!ui.ready_to_apply(true));
        assert!(ui.preview_arguments.is_none());
        ui.digest = None;
        ui.restore_context(context.clone());
        assert_eq!(
            ui.material_id,
            Some(1137),
            "missing library must not select Unknown"
        );
        assert_eq!(ui.choice_count(), 0);
        assert!(ui.global_arguments().is_none());
        ui.digest = Some("e".repeat(64));
        ui.restore_context(context);
        assert_eq!(
            ui.material_id,
            Some(1137),
            "different snapshot must not select Unknown"
        );
        assert_eq!(ui.choice_count(), 0);
        assert!(!ui.ready_to_apply(true));
    }

    #[test]
    fn completion_requires_original_lineage_and_authoritative_accepted_state() {
        let ui = global_ui();
        let origin = ui.origin.unwrap();
        let mut accepted =
            reply(json!({"changed":true,"selection_epoch":9,"context_fingerprint":"new"}));
        accepted.session.document_id = "doc".into();
        accepted.session.revision = 8;
        let mut current = accepted.session.clone();
        let disposition =
            |reply: &LiveReply, metadata: &SessionMetadata, epoch, fingerprint: &str| {
                completion_disposition(&origin, reply, metadata, epoch, fingerprint, true)
            };
        assert_eq!(
            disposition(&accepted, &current, 9, "new"),
            CompletionDisposition::CurrentSuccess
        );
        current.document_id = "replacement".into();
        assert_eq!(
            disposition(&accepted, &current, 9, "new"),
            CompletionDisposition::Obsolete
        );
        current.document_id = "doc".into();
        current.revision = 9;
        assert_eq!(
            disposition(&accepted, &current, 9, "new"),
            CompletionDisposition::Obsolete
        );
        current.revision = 8;
        assert_eq!(
            disposition(&accepted, &current, 11, "new"),
            CompletionDisposition::Obsolete
        );
        assert_eq!(
            disposition(&accepted, &current, 9, "other"),
            CompletionDisposition::Obsolete
        );
        accepted.result.as_mut().unwrap()["changed"] = json!(false);
        accepted.session.revision = 7;
        current.revision = 7;
        assert_eq!(
            disposition(&accepted, &current, 9, "new"),
            CompletionDisposition::CurrentSuccess
        );
        accepted.ok = false;
        assert_eq!(
            disposition(&accepted, &current, 9, &"b".repeat(64)),
            CompletionDisposition::CurrentFailure
        );
        current.document_id = "replacement".into();
        assert_eq!(
            disposition(&accepted, &current, 9, &"b".repeat(64)),
            CompletionDisposition::Obsolete
        );
    }
    #[test]
    fn operation_summary_uses_actual_values_and_reports_mixed_artwork() {
        let mut controller = lasercraft::Controller::new();
        controller.add_rectangle(10., 10., 10., 10.).unwrap();
        assert_eq!(
            current_settings(controller.document(), VectorOperation::Score),
            "1.0% · 20.0 mm/s · 1 pass"
        );
        controller.add_rectangle(30., 10., 10., 10.).unwrap();
        let mut document = controller.document().clone();
        document.processing_settings[1].score.settings.power_percent = 50.;
        assert_eq!(
            current_settings(&document, VectorOperation::Score),
            "Varies by artwork"
        );
    }
    #[test]
    fn required_navigation_never_substitutes_an_available_operation_or_selects_a_row() {
        let mut ui = global_ui();
        assert_eq!(
            ui.first_required_setting(),
            Some((VectorOperation::Score, Some(0)))
        );
        assert!(ui.choices.is_empty());
        ui.stage_global(0);
        assert_eq!(
            ui.first_required_setting(),
            Some((VectorOperation::Fill, Some(1)))
        );
        ui.recipes.remove(1);
        assert_eq!(
            ui.first_required_setting(),
            Some((VectorOperation::Fill, None))
        );
        assert_eq!(ui.choice_count(), 1);
        ui = global_ui();
        for i in 0..3 {
            ui.stage_global(i);
        }
        assert_eq!(ui.first_required_setting(), None);
        ui.material_id = None;
        ui.clear_choices();
        assert_eq!(ui.first_required_setting(), None);
    }
    #[test]
    fn navigation_identity_survives_choices_and_preview_but_retires_replaced_content() {
        let mut ui = global_ui();
        let original = ui.navigation_identity();
        ui.stage_global(0);
        ui.busy = true;
        ui.generation += 1;
        ui.preview = Some(json!({"pending":"synthetic"}));
        assert_eq!(ui.navigation_identity(), original);
        ui.query = "Birch".into();
        assert_ne!(ui.navigation_identity(), original);
        ui.query.clear();
        ui.recipe_offset = 20;
        assert_ne!(ui.navigation_identity(), original);
        ui.recipe_offset = 0;
        ui.material_offset = 20;
        assert_ne!(ui.navigation_identity(), original);
        ui.material_offset = 0;
        ui.material_id = Some(42);
        assert_ne!(ui.navigation_identity(), original);
        ui.material_id = Some(1137);
        ui.digest = Some("c".repeat(64));
        assert_ne!(ui.navigation_identity(), original);
        ui.digest = Some("a".repeat(64));
        ui.recipes[0]["id"] = json!(77);
        assert_ne!(ui.navigation_identity(), original);
        ui.recipes[0]["id"] = json!(1087245);
        assert_eq!(ui.navigation_identity(), original);
        ui.origin = None;
        assert_ne!(ui.navigation_identity(), original);
    }
    #[test]
    fn capabilities_require_accepted_exact_current_request_and_retained_identity() {
        let mut ui = global_ui();
        assert_eq!(ui.choice_count(), 0);
        assert!(ui.choice_status(true).unwrap().contains("Select Apply"));
        ui.stage_global(0);
        assert!(ui.operation_chosen(VectorOperation::Score));
        assert!(!ui.operation_chosen(VectorOperation::Fill));
        assert!(ui.choice_status(true).unwrap().contains("Select Apply"));
        ui.stage_global(1);
        ui.stage_global(2);
        assert!(!ui.capabilities(true, None).recommended_one_click);
        ui.busy = true;
        assert!(
            ui.choice_status(true)
                .unwrap()
                .contains("Checking material settings…")
        );
        ui.busy = false;
        let identity = MaterialIdentity {
            id: 1137,
            name: "Birch".into(),
            category: "Wood".into(),
            catalogue_snapshot_sha256: "a".repeat(64),
            source_manifest_sha256: "c".repeat(64),
            source_detail_sha256: "d".repeat(64),
        };
        ui.preview = Some(json!({"context":{"material":identity}}));
        assert!(!ui.ready_to_apply(true));
        ui.preview_arguments = ui.global_arguments();
        assert_eq!(
            ui.capabilities(true, Some(&identity)),
            Capabilities {
                current_one_click: true,
                recommended_one_click: true,
                effect_preview: false
            }
        );
        assert!(ui.choice_status(true).unwrap().contains("Ready to apply"));
        assert!(!ui.capabilities(false, Some(&identity)).current_one_click);
        assert!(
            !ui.capabilities(false, Some(&identity))
                .recommended_one_click
        );
        let mut other = identity.clone();
        other.id = 42;
        assert!(!ui.capabilities(true, Some(&other)).current_one_click);
        other = identity.clone();
        other.source_detail_sha256 = "e".repeat(64);
        assert!(!ui.capabilities(true, Some(&other)).current_one_click);
        assert!(!ui.capabilities(true, None).current_one_click);
        ui.choices[0].variant_id += 1;
        assert!(!ui.ready_to_apply(true));
        ui.choices[0].variant_id -= 1;
        ui.digest = None;
        assert!(!ui.capabilities(true, Some(&identity)).current_one_click);
        ui.material_id = None;
        assert!(ui.choice_status(true).is_none());
        assert!(!ui.capabilities(true, Some(&identity)).recommended_one_click);
    }
    #[test]
    fn material_label_preserves_vendor_name_and_only_omits_matching_metric_token() {
        let label = |name: &str, thickness: Value| {
            material_label(&json!({"names":{"en":name},"thickness":thickness}))
        };
        for name in [
            "1/8\"(3mm) Birch Plywood",
            "Birch (3 mm)",
            "Birch 3.0 mm",
            "Birch ( 3 mm )",
        ] {
            assert_eq!(label(name, json!({"source_decimal":"3"})), name);
        }
        for name in [
            "Birch (13mm)",
            "Birch 0.3mm",
            "Birch x3mm",
            "Birch 3mmx",
            "Birch 1/8\"",
        ] {
            assert_eq!(
                label(name, json!({"source_decimal":"3"})),
                format!("{name} · 3 mm")
            );
        }
        assert_eq!(
            label("Birch (3mm)", json!({"source_decimal":"6"})),
            "Birch (3mm) · 6 mm"
        );
        assert_eq!(
            label("Unknown Material", json!("unspecified")),
            "Unknown Material · thickness unspecified"
        );
        assert_eq!(label("Birch", Value::Null), "Birch · thickness unspecified");
    }

    #[test]
    fn global_choices_keep_one_exact_variant_per_operation_and_keep_fill() {
        let mut ui = global_ui();
        let automatic: ApplyCanvasMaterial =
            serde_json::from_value(ui.global_arguments().unwrap()).unwrap();
        assert!(automatic.explicit_variants.is_empty());
        assert!(ui.stage_global(0));
        assert!(ui.stage_global(1));
        // Operations left unchosen take the material's defaults.
        assert_eq!(
            ui.global_arguments().unwrap()["explicit_variants"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(ui.stage_global(2));
        let args: ApplyCanvasMaterial =
            serde_json::from_value(ui.global_arguments().unwrap()).unwrap();
        assert_eq!(args.explicit_variants.len(), 3);
        assert_eq!(args.explicit_variants[1].operation, VectorOperation::Fill);
        assert_eq!(args.explicit_variants[1].variant_id, 1087246);
        assert_eq!(args.expected_selection_epoch, 9);
        assert!(ui.stage_global(0));
        assert_eq!(ui.choices.len(), 3);
        ui.recipes[1]["key"]["laser_power_code"] = json!("10");
        assert!(!ui.stage_global(1));
    }
    #[test]
    fn source_cache_and_cancel_never_retarget_staged_global_choice() {
        let mut ui = global_ui();
        let origin = ui.origin.clone().unwrap();
        let mut meta = reply(json!({})).session;
        meta.document_id = "doc".into();
        meta.revision = 7;
        assert!(origin.current(&meta, 9, &"b".repeat(64)));
        assert!(!origin.current(&meta, 11, &"b".repeat(64)));
        meta.revision = 8;
        assert!(!origin.current(&meta, 9, &"b".repeat(64)));
        meta.revision = 7;
        meta.document_id = "new".into();
        assert!(!origin.current(&meta, 9, &"b".repeat(64)));
        for i in 0..3 {
            assert!(ui.stage_global(i));
        }
        ui.preview_arguments = ui.global_arguments();
        ui.preview = Some(json!({"changed":true}));
        ui.observe_digest(Some("c".repeat(64)));
        assert!(ui.choices.is_empty());
        assert!(ui.preview.is_none());
        assert_eq!(ui.origin, Some(origin));
        ui.close();
        assert!(!ui.open);
        assert!(ui.origin.is_none());
        assert!(ui.global_arguments().is_none());
    }
    #[test]
    fn unknown_arguments_do_not_require_catalogue_or_selected_artwork() {
        let mut ui = global_ui();
        ui.material_id = None;
        ui.digest = None;
        let args: ApplyCanvasMaterial =
            serde_json::from_value(ui.global_arguments().unwrap()).unwrap();
        assert!(matches!(args.material_choice, MaterialChoice::Unknown));
        assert!(args.explicit_variants.is_empty());
        assert!(args.expected_catalogue_sha256.is_none());
        let request = ui
            .origin
            .as_ref()
            .unwrap()
            .request("apply_canvas_material", serde_json::to_value(args).unwrap());
        assert_eq!(request.expected_document_id.as_deref(), Some("doc"));
        assert_eq!(request.expected_revision, Some(7));
    }

    #[test]
    fn online_page_without_cache_and_detail_snapshot_are_admitted_by_generation() {
        let mut ui = MaterialUi::default();
        let generation = ui.next_request();
        assert!(ui.accept(
            generation,
            RequestKind::Search,
            &reply(json!({
                "source":"online", "snapshot_sha256":null,"total":1,"materials":[{"id":7}]
            }))
        ));
        assert_eq!(ui.materials.len(), 1);
        ui.material_id = Some(7);
        let generation = ui.next_request();
        assert!(ui.accept(generation, RequestKind::Recipes, &reply(json!({
            "source":"recent", "snapshot_sha256":"new-details", "material_id":7,"total":0,"recipes":[]
        }))));
        assert_eq!(ui.digest.as_deref(), Some("new-details"));
        assert_eq!(ui.material_id, Some(7));
        assert!(!ui.accept(
            generation.wrapping_sub(1),
            RequestKind::Search,
            &reply(json!({
                "source":"online","snapshot_sha256":null,"total":0,"materials":[]
            }))
        ));
        assert_eq!(ui.material_id, Some(7));
    }

    #[test]
    fn stale_pages_and_replacement_clear_staged_exact_recipe() {
        let mut ui = MaterialUi::default();
        ui.observe_digest(Some("a".into()));
        let old = ui.next_request();
        ui.observe_digest(Some("b".into()));
        assert!(!ui.accept(
            old,
            RequestKind::Search,
            &reply(json!({"snapshot_sha256":"a","total":1,"materials":[{"id":7}]}))
        ));
        assert!(ui.materials.is_empty());
        ui.material_id = Some(7);
        let generation = ui.next_request();
        let row = json!({"id":17,"key":{"material_id":7},"settings":{"power_percent":90},"unsupported_reason":null});
        assert!(ui.accept(
            generation,
            RequestKind::Recipes,
            &reply(json!({"snapshot_sha256":"b","material_id":7,"total":1,"recipes":[row]}))
        ));
        assert!(ui.select_recipe(0));
        assert_eq!(ui.staged.as_ref().unwrap().variant_id, 17);
        ui.observe_digest(Some("c".into()));
        assert!(ui.staged.is_none());
        assert!(ui.recipes.is_empty());
    }

    #[test]
    fn unsupported_recipe_cannot_stage() {
        let mut ui = MaterialUi::default();
        ui.observe_digest(Some("digest".into()));
        ui.recipes
            .push(json!({"id":3,"key":{},"settings":null,"unsupported_reason":"unsupported"}));
        assert!(!ui.select_recipe(0));
    }

    #[test]
    fn rows_are_readable_while_exact_identity_remains_in_details() {
        assert_eq!(
            material_label(&json!({"names":{"en":"Birch"},"thickness":{"source_decimal":"3"}})),
            "Birch · 3 mm"
        );
        let row = json!({"id":17,"key":{"material_id":7,"device_code":"ZH009","head_code":"LASER","laser_source_code":"blue","laser_power_code":"20","processing_mode":"LASER_PLANE","processing_type":"VECTOR_CUTTING","thickness":{"source_decimal":"3"},"plan_type":null},
            "settings":{"power_percent":90,"speed_mm_s":6,"passes":1},"is_default":true,"unsupported_reason":null,"excluded_by_device_projection":["minPower"]});
        let label = recipe_label(&row);
        assert!(label.contains(
            "#17 · M1 Ultra · Laser · 20 W · Blue laser · Flat surface · Cut · No plan type · 3 mm"
        ));
        assert!(label.contains("90% power · 6 mm/s · 1 pass"));
        assert!(label.contains("source default"));
        assert!(!label.contains("LASER_PLANE"));
        assert!(recipe_details(&row).contains("excluded minPower"));
        for (field, value) in [
            ("laser_source_code", json!("infrared")),
            ("processing_mode", json!("RELIEF_PROCESS")),
            ("plan_type", json!("OTHER")),
        ] {
            let mut alternate = row.clone();
            alternate["key"][field] = value;
            assert_ne!(recipe_label(&row), recipe_label(&alternate));
        }
        let mut same_variant = row.clone();
        same_variant["id"] = json!(18);
        assert_ne!(recipe_label(&row), recipe_label(&same_variant));
    }

    #[test]
    fn attributed_name_requires_matching_digest_and_exact_material() {
        let mut ui = MaterialUi::default();
        ui.observe_digest(Some("a".into()));
        let generation = ui.begin_name_lookup("a", 8).unwrap();
        assert!(ui.accept_name_lookup(generation, "a", 8, &reply(json!({"snapshot_sha256":"a","material":{"id":8,"names":{"en":"Birch"},"thickness":{"source_decimal":"3"}}}))));
        assert_eq!(ui.matching_name("a", 8), Some("Birch"));
        assert_eq!(ui.matching_name("a", 7), None);
        ui.observe_digest(Some("b".into()));
        assert_eq!(ui.matching_name("a", 8), None);
        assert!(ui.begin_name_lookup("a", 8).is_none());
        let stale = ui.begin_name_lookup("b", 8).unwrap();
        assert!(ui.accept_name_lookup(
            stale,
            "b",
            8,
            &reply(json!({"snapshot_sha256":"a","material":{"id":8,"names":{"en":"Wrong"}}}))
        ));
        assert!(ui.matching_name("b", 8).is_none());
    }
}
