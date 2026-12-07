//! In-process verification tests, compiled into one binary. Tests that open
//! real sockets are separate targets in Cargo.toml.
#[path = "arc_model_adapter.rs"]
mod arc_model_adapter;
#[path = "archive_adapter.rs"]
mod archive_adapter;
#[path = "canonical_transfer_adapter.rs"]
mod canonical_transfer_adapter;
#[path = "clipboard_adapter.rs"]
mod clipboard_adapter;
#[path = "clipboard_sequences.rs"]
mod clipboard_sequences;
#[path = "conic_selector_adapter.rs"]
mod conic_selector_adapter;
#[path = "discovery_owner_boundaries.rs"]
mod discovery_owner_boundaries;
#[path = "discovery_review_history.rs"]
mod discovery_review_history;
#[path = "editor_clipboard_document_lineage.rs"]
mod editor_clipboard_document_lineage;
#[path = "frame_plan_cli.rs"]
mod frame_plan_cli;
#[path = "geometry_transform_sequences.rs"]
mod geometry_transform_sequences;
#[path = "import_resource_faults.rs"]
mod import_resource_faults;
#[path = "import_svg_file_boundaries.rs"]
mod import_svg_file_boundaries;
#[path = "import_view_owner.rs"]
mod import_view_owner;
#[path = "local_numeric_boundary_corpus.rs"]
mod local_numeric_boundary_corpus;
#[path = "local_preview_boundaries.rs"]
mod local_preview_boundaries;
#[path = "local_query_contracts.rs"]
mod local_query_contracts;
#[path = "material_authority_boundaries.rs"]
mod material_authority_boundaries;
#[path = "material_contracts.rs"]
mod material_contracts;
#[path = "material_provider_adapters.rs"]
mod material_provider_adapters;
#[path = "material_search_publication.rs"]
mod material_search_publication;
#[path = "material_service_closure.rs"]
mod material_service_closure;
#[path = "mixed_parent_payload_sequences.rs"]
mod mixed_parent_payload_sequences;
#[path = "object_tree_cleanup.rs"]
mod object_tree_cleanup;
#[path = "original_fixture_adapter.rs"]
mod original_fixture_adapter;
#[path = "planned_transfer_adapter.rs"]
mod planned_transfer_adapter;
#[path = "playback_sequences.rs"]
mod playback_sequences;
#[path = "processing_action_boundaries.rs"]
mod processing_action_boundaries;
#[path = "processing_owner_drop.rs"]
mod processing_owner_drop;
#[path = "processing_settings_sequences.rs"]
mod processing_settings_sequences;
#[path = "public_discovery_admission.rs"]
mod public_discovery_admission;
#[path = "rectangle_draw_sequences.rs"]
mod rectangle_draw_sequences;
#[path = "regional_frame_engine.rs"]
mod regional_frame_engine;
#[path = "sample_projects.rs"]
mod sample_projects;
#[path = "session_constructor_boundaries.rs"]
mod session_constructor_boundaries;
#[path = "session_playback_adapter_time.rs"]
mod session_playback_adapter_time;
#[path = "session_playback_time.rs"]
mod session_playback_time;
#[path = "spaced_model_adapter.rs"]
mod spaced_model_adapter;
#[path = "text_sequences.rs"]
mod text_sequences;
#[path = "vector_adapter.rs"]
mod vector_adapter;
#[path = "workspace_sequences.rs"]
mod workspace_sequences;
