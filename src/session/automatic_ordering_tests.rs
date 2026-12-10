//! Shared policy/preparation proof only; no adapter, device or native UI claims.
use super::*;
use crate::model::ProcessingDocumentOrdering;
use crate::process_preparation::{
    ProcessMaterialSelection, ProcessPlacementSelection, RoutingStartSelection,
};
use crate::score::PlanarTranslation;

fn fresh() -> SessionOwner {
    struct NoNetwork;
    impl crate::transport::connector::ByteStreamConnector for NoNetwork {
        fn connect(
            &self,
            _: &crate::transport::IdentityEndpoint,
            _: crate::transport::ConnectionRole,
            _: Duration,
            _: Instant,
        ) -> Result<
            Box<dyn crate::transport::connector::PendingByteStream>,
            crate::transport::TransportError,
        > {
            panic!("offline automatic policy reached connector")
        }
    }
    SessionOwner::new_with_dependencies(SessionDependencies {
        device: crate::device::DeviceOwner::new_with_connector(None, Arc::new(NoNetwork)),
        fonts: Arc::new(
            crate::text::FontRegistry::from_faces(vec![crate::text::FontFaceInput {
                bytes: include_bytes!("../../crates/model/assets/fonts/Lato-Regular.ttf").to_vec(),
                face_index: 0,
            }])
            .unwrap(),
        ),
        network_services: NetworkServices::Disabled,
    })
    .unwrap()
}
fn fixture() -> SessionOwner {
    let handle_owner = fresh();
    let handle = handle_owner.client();
    let mut document = Document::default();
    for (id, x, y, width, height) in [
        (1, 10.0, 10.0, 50.0, 50.0),
        (2, 20.0, 20.0, 10.0, 10.0),
        (3, 100.0, 100.0, 10.0, 10.0),
    ] {
        document.shapes.push(crate::model::Shape::Rectangle {
            id,
            x,
            y,
            width,
            height,
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
        });
    }
    document.initialize_vector_bindings();
    for assignment in &mut document.processing_settings {
        assignment.active_operation = crate::material_context::VectorOperation::Cut;
    }
    handle
        .state
        .lock()
        .document
        .controller
        .load_json(&document.to_json().unwrap())
        .unwrap();
    let reply = handle.action(
        "set_preparation_distance",
        json!({"value_mm":10.0,"expected_preparation_revision":0}),
        false,
    );
    assert!(reply.ok, "{reply:?}");
    handle_owner
}
fn request(handle: &SessionHandle, action: &str, arguments: Value) -> LiveReply {
    let meta = handle.metadata();
    handle.request(CommandRequest {
        command: crate::command::Command::parse(action, arguments).unwrap(),
        expected_document_id: Some(meta.document_id),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    })
}
fn auto(handle: &SessionHandle) {
    let reply = request(
        handle,
        "set_processing_ordering",
        json!({"ordering":"auto_contained_nearby"}),
    );
    assert!(reply.ok, "{reply:?}");
}
fn selection(start: Option<RoutingStartSelection>) -> OrdinaryProcessSelection {
    OrdinaryProcessSelection {
        routing_start: start,
        accessory_policy: crate::accessory_policy::ProcessAccessoryPolicy::NeutralOffline,
        material: ProcessMaterialSelection::UnknownWithoutDetail {},
        placement: ProcessPlacementSelection::DocumentCoordinates {},
    }
}
fn offline(x_um: i64) -> OrdinaryProcessSelection {
    selection(Some(RoutingStartSelection::OfflineEmitted {
        x_um,
        y_um: 15_000,
    }))
}
fn set(
    handle: &SessionHandle,
    value: OrdinaryProcessSelection,
) -> Result<OrdinaryProcessContextStatus, ActionError> {
    let meta = handle.metadata();
    let status = handle.ordinary_process_context_status();
    handle.set_ordinary_process_context(
        &meta.document_id,
        meta.revision,
        value,
        status.selection_revision,
    )
}
fn prepare(handle: &SessionHandle) -> Result<OrdinaryProcessPrepared, ActionError> {
    let meta = handle.metadata();
    let selected = handle.ordinary_process_context_status();
    handle.prepare_ordinary_process(
        &meta.document_id,
        meta.revision,
        selected.selection_revision,
        selected.preparation_distance.revision,
    )
}
#[test]
fn automatic_policy_history_and_project_roundtrip_preserve_explicit_mode() {
    let handle_owner = fixture();
    let handle = handle_owner.client();
    assert_eq!(
        handle
            .state
            .lock()
            .document
            .controller
            .document()
            .processing_ordering,
        ProcessingDocumentOrdering::DocumentOrder
    );
    auto(&handle);
    assert!(request(&handle, "undo", json!({})).ok);
    assert_eq!(
        handle
            .state
            .lock()
            .document
            .controller
            .document()
            .processing_ordering,
        ProcessingDocumentOrdering::DocumentOrder
    );
    assert!(request(&handle, "redo", json!({})).ok);
    assert_eq!(
        handle
            .state
            .lock()
            .document
            .controller
            .document()
            .processing_ordering,
        ProcessingDocumentOrdering::AutoContainedNearby
    );
    let bytes = handle
        .state
        .lock()
        .document
        .controller
        .project_bytes()
        .unwrap();
    let reopened_owner = fresh();
    let reopened = reopened_owner.client();
    reopened
        .state
        .lock()
        .document
        .controller
        .load_project_bytes(&bytes)
        .unwrap();
    assert_eq!(
        reopened
            .state
            .lock()
            .document
            .controller
            .document()
            .processing_ordering,
        ProcessingDocumentOrdering::AutoContainedNearby
    );
    assert!(
        reopened
            .ordinary_process_context_status()
            .selection
            .is_none()
    );
    assert_eq!(
        set(&reopened, selection(None)).unwrap_err().code,
        "automatic_routing_start_required"
    );
    assert!(set(&reopened, offline(15_000)).is_ok());
    handle_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
    reopened_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
}
#[test]
fn invalid_missing_and_live_starts_refuse_without_selection_mutation_then_prepare_recovers() {
    let handle_owner = fixture();
    let handle = handle_owner.client();
    auto(&handle);
    let before = handle.ordinary_process_context_status();
    for (value, code) in [
        (selection(None), "automatic_routing_start_required"),
        (
            selection(Some(RoutingStartSelection::ObservedHead {})),
            "observed_routing_start_unsupported",
        ),
        (
            offline(crate::automatic_vector_ordering::MAX_COORDINATE_UM + 1),
            "invalid_routing_start",
        ),
    ] {
        assert_eq!(set(&handle, value).unwrap_err().code, code);
        assert_eq!(
            handle.ordinary_process_context_status().selection_revision,
            before.selection_revision
        );
        assert!(handle.ordinary_process_context_status().selection.is_none());
    }
    let mut wire = serde_json::to_value(offline(15000)).unwrap();
    wire["routing_start"]["extra"] = json!(true);
    assert!(serde_json::from_value::<OrdinaryProcessSelection>(wire).is_err());
    set(&handle, offline(15000)).unwrap();
    let prepared = prepare(&handle).unwrap();
    let binding = prepared
        .candidate
        .ordinary_process_binding
        .as_ref()
        .unwrap();
    let route = binding.automatic_ordering.as_ref().unwrap();
    assert_eq!(
        route.visits.iter().map(|v| v.source_id).collect::<Vec<_>>(),
        [2, 1, 3]
    );
    assert_eq!(
        route.start,
        RoutingStartSelection::OfflineEmitted {
            x_um: 15000,
            y_um: 15000
        }
    );
    assert_eq!(
        binding.planner_revision,
        crate::automatic_vector_ordering::PLANNER_REVISION
    );
    assert_eq!(
        binding.vector_plan_qualification,
        crate::automatic_vector_mapping::MAPPING_REVISION
    );
    assert_eq!(
        prepared.candidate.gcode_sha256,
        prepared.prepared_preview.gcode_sha256
    );
    handle_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
}
#[test]
fn selection_and_revision_races_refuse_publication_and_next_prepare_recovers() {
    let handle_owner = fixture();
    let handle = handle_owner.client();
    auto(&handle);
    let selected = set(&handle, offline(15000)).unwrap();
    let meta = handle.metadata();
    let first = prepare(&handle).unwrap();
    let changed = set(&handle, offline(15001)).unwrap();
    assert!(
        handle
            .prepare_ordinary_process(
                &meta.document_id,
                meta.revision,
                selected.selection_revision,
                selected.preparation_distance.revision
            )
            .is_err()
    );
    let second = prepare(&handle).unwrap();
    assert_ne!(
        first
            .candidate
            .ordinary_process_binding
            .as_ref()
            .unwrap()
            .automatic_ordering
            .as_ref()
            .unwrap()
            .input_sha256,
        second
            .candidate
            .ordinary_process_binding
            .as_ref()
            .unwrap()
            .automatic_ordering
            .as_ref()
            .unwrap()
            .input_sha256
    );
    let race = handle.prepare_ordinary_process_with(
        &meta.document_id,
        meta.revision,
        changed.selection_revision,
        changed.preparation_distance.revision,
        || {
            set(&handle, offline(15002)).unwrap();
        },
    );
    assert!(race.is_err());
    assert!(handle.state.lock().job.upload_candidate.is_none());
    assert!(prepare(&handle).is_ok());
    handle.add_rectangle(200.0, 200.0, 10.0, 10.0).unwrap();
    assert!(
        handle
            .prepare_ordinary_process(
                &meta.document_id,
                meta.revision,
                changed.selection_revision,
                changed.preparation_distance.revision
            )
            .is_err()
    );
    assert!(prepare(&handle).is_ok());
    handle_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
}
#[test]
fn unqualified_auto_has_no_legacy_fallback_and_manual_can_recover() {
    let handle_owner = fixture();
    let handle = handle_owner.client();
    auto(&handle);
    set(&handle, offline(15000)).unwrap();
    {
        let state = handle.state.lock();
        assert_eq!(
            crate::job::prepare_planar_job(
                state.document.controller.document(),
                crate::job::PlanarJobContext {
                    profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
                    material_category: MaterialCategory::Wood,
                    translation: PlanarTranslation::document_coordinates(),
                    manual_distance_mm: None
                }
            )
            .unwrap_err()
            .code(),
            "automatic_routing_start_required"
        );
    }
    handle.add_rectangle(200.0004, 200.0, 10.0, 10.0).unwrap();
    assert_eq!(
        prepare(&handle).unwrap_err().code,
        "automatic_vector_preparation_refused"
    );
    assert!(handle.state.lock().job.upload_candidate.is_none());
    assert!(
        request(
            &handle,
            "set_processing_ordering",
            json!({"ordering":"document_order"})
        )
        .ok
    );
    let prepared = prepare(&handle).unwrap();
    assert!(
        prepared
            .candidate
            .ordinary_process_binding
            .as_ref()
            .unwrap()
            .automatic_ordering
            .is_none()
    );
    handle_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
}
#[test]
fn every_unqualified_compiler_refuses_auto_and_explicit_backend_succeeds() {
    let handle_owner = fixture();
    let handle = handle_owner.client();
    auto(&handle);
    let state = handle.state.lock();
    let document = state.document.controller.document();
    let context = crate::job::PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: None,
    };
    assert_eq!(
        crate::processing::compile_processing_document(document, context.translation).unwrap_err(),
        crate::processing::ProcessingError::AutomaticRoutingStartRequired
    );
    assert_eq!(
        crate::prepared_processing::compile_prepared_document(document, context.translation)
            .unwrap_err()
            .code(),
        "automatic_routing_start_required"
    );
    assert_eq!(
        crate::job::prepare_planar_job(document, context)
            .unwrap_err()
            .code(),
        "automatic_routing_start_required"
    );
    assert_eq!(
        crate::job::prepare_ordinary_planar_job(document, context)
            .unwrap_err()
            .code(),
        "automatic_routing_start_required"
    );
    assert!(
        crate::automatic_vector_mapping::prepare(
            document,
            context,
            crate::automatic_vector_ordering::GridPoint {
                x_um: 15000,
                y_um: 15000
            }
        )
        .is_ok()
    );
    drop(state);
    handle_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
}

#[test]
fn changing_policy_requires_a_new_explicit_start_without_mutating_old_selection() {
    let handle_owner = fixture();
    let handle = handle_owner.client();
    let old = set(&handle, selection(None)).unwrap();
    auto(&handle);
    assert_eq!(
        prepare(&handle).unwrap_err().code,
        "automatic_routing_start_required"
    );
    assert_eq!(
        handle.ordinary_process_context_status().selection_revision,
        old.selection_revision
    );
    assert!(handle.state.lock().job.upload_candidate.is_none());
    set(&handle, offline(15000)).unwrap();
    assert!(prepare(&handle).is_ok());
    handle_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
}

#[test]
fn manual_priority_override_survives_auto_and_shared_wire_start_selection() {
    let handle_owner = fixture();
    let handle = handle_owner.client();
    for id in 1..=3 {
        assert!(
            request(
                &handle,
                "set_planning_keys",
                json!({"targets":[{"kind":"shape","id":id}],"layer_id":1,"priority_id":id})
            )
            .ok
        );
    }
    assert!(
        request(
            &handle,
            "set_processing_ordering",
            json!({"ordering":"stable_layer_priority"})
        )
        .ok
    );
    let keys = handle
        .state
        .lock()
        .document
        .controller
        .document()
        .planning_assignments
        .clone();
    set(&handle, selection(None)).unwrap();
    let manual = prepare(&handle).unwrap();
    auto(&handle);
    let selected = handle.ordinary_process_context_status();
    let reply = request(
        &handle,
        "set_ordinary_process_context",
        json!({"selection":offline(15000),"expected_selection_revision":selected.selection_revision}),
    );
    assert!(reply.ok, "{reply:?}");
    let automatic = prepare(&handle).unwrap();
    assert_eq!(
        automatic
            .candidate
            .ordinary_process_binding
            .as_ref()
            .unwrap()
            .automatic_ordering
            .as_ref()
            .unwrap()
            .visits
            .iter()
            .map(|v| v.source_id)
            .collect::<Vec<_>>(),
        [2, 1, 3]
    );
    assert_eq!(
        handle
            .state
            .lock()
            .document
            .controller
            .document()
            .planning_assignments,
        keys
    );
    assert!(
        request(
            &handle,
            "set_processing_ordering",
            json!({"ordering":"stable_layer_priority"})
        )
        .ok
    );
    let restored = prepare(&handle).unwrap();
    assert_eq!(
        restored.candidate.gcode_sha256,
        manual.candidate.gcode_sha256
    );
    assert!(
        restored
            .candidate
            .ordinary_process_binding
            .as_ref()
            .unwrap()
            .automatic_ordering
            .is_none()
    );
    assert_eq!(
        handle
            .state
            .lock()
            .document
            .controller
            .document()
            .planning_assignments,
        keys
    );
    handle_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
}

#[test]
fn legacy_selection_serialization_omits_routing_start() {
    let value = serde_json::to_value(selection(None)).unwrap();
    assert!(value.get("routing_start").is_none());
    assert_eq!(
        serde_json::from_value::<OrdinaryProcessSelection>(value).unwrap(),
        selection(None)
    );
}

#[test]
fn automatic_freshness_accepts_only_current_policy_and_complete_matching_receipt() {
    let handle_owner = fixture();
    let handle = handle_owner.client();
    auto(&handle);
    set(&handle, offline(15000)).unwrap();
    let prepared = prepare(&handle).unwrap();
    let binding = prepared.candidate.ordinary_process_binding.unwrap();
    let current = |binding: &crate::upload_attempt::OrdinaryProcessBinding| {
        SessionHandle::ordinary_binding_current(&handle.state.lock(), &handle.device, binding)
    };
    assert!(current(&binding));
    for bad in 0..5 {
        let mut changed = binding.clone();
        match bad {
            0 => changed.automatic_ordering = None,
            1 => changed.planner_revision = crate::vector_planning::ORDINARY_PLANNER_REVISION,
            2 => {
                changed
                    .automatic_ordering
                    .as_mut()
                    .unwrap()
                    .planner_revision = "unknown"
            }
            3 => {
                changed
                    .automatic_ordering
                    .as_mut()
                    .unwrap()
                    .mapping_revision = "unknown"
            }
            _ => {
                changed.automatic_ordering.as_mut().unwrap().start =
                    RoutingStartSelection::OfflineEmitted {
                        x_um: 15001,
                        y_um: 15000,
                    }
            }
        }
        assert!(!current(&changed), "invalid receipt case {bad}");
    }
    assert!(
        request(
            &handle,
            "set_processing_ordering",
            json!({"ordering":"document_order"})
        )
        .ok
    );
    assert!(!current(&binding));
    let manual = prepare(&handle)
        .unwrap()
        .candidate
        .ordinary_process_binding
        .unwrap();
    assert!(current(&manual));
    let mut forged = manual.clone();
    forged.automatic_ordering = binding.automatic_ordering.clone();
    assert!(!current(&forged));
    auto(&handle);
    let recovered = prepare(&handle)
        .unwrap()
        .candidate
        .ordinary_process_binding
        .unwrap();
    assert!(current(&recovered));
    handle_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
}
