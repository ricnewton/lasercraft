//! In-process integration tests, compiled into one binary so the suite links
//! once instead of once per file. Tests that open real sockets or start the
//! simulator process are separate targets in Cargo.toml (the socket lane).
#[path = "accessory_policy.rs"]
mod accessory_policy;
#[path = "accessory_policy_adapters.rs"]
mod accessory_policy_adapters;
#[path = "arrays.rs"]
mod arrays;
#[path = "attended_upload_backend.rs"]
mod attended_upload_backend;
#[path = "attended_upload_session.rs"]
mod attended_upload_session;
#[path = "automation.rs"]
mod automation;
#[path = "automation_quick_start.rs"]
mod automation_quick_start;
#[path = "bed_photo.rs"]
mod bed_photo;
#[path = "canvas_material.rs"]
mod canvas_material;
#[path = "catalogue_concurrent_writes.rs"]
mod catalogue_concurrent_writes;
#[path = "checksum.rs"]
mod checksum;
#[path = "cli_commands.rs"]
mod cli_commands;
#[path = "clip_mask.rs"]
mod clip_mask;
#[path = "clipboard_core.rs"]
mod clipboard_core;
#[path = "clipboard_processes.rs"]
mod clipboard_processes;
#[path = "codes.rs"]
mod codes;
#[path = "composition.rs"]
mod composition;
#[path = "composition_adapters.rs"]
mod composition_adapters;
#[path = "curve_processing.rs"]
mod curve_processing;
#[path = "curves_core.rs"]
mod curves_core;
#[path = "device_discovery.rs"]
mod device_discovery;
#[path = "device_identity.rs"]
mod device_identity;
#[path = "device_setting_adapters.rs"]
mod device_setting_adapters;
#[path = "display_units.rs"]
mod display_units;
#[path = "editor_canvas_transform.rs"]
mod editor_canvas_transform;
#[path = "ellipse_creation.rs"]
mod ellipse_creation;
#[path = "engraving_geometry.rs"]
mod engraving_geometry;
#[path = "engraving_outline.rs"]
mod engraving_outline;
#[path = "engraving_outline_adapters.rs"]
mod engraving_outline_adapters;
#[path = "envelope.rs"]
mod envelope;
#[path = "explicit_accessories.rs"]
mod explicit_accessories;
#[path = "external_owner_lifecycle.rs"]
mod external_owner_lifecycle;
#[path = "file_heartbeat.rs"]
mod file_heartbeat;
#[path = "file_transfer.rs"]
mod file_transfer;
#[path = "fill_options_adapters.rs"]
mod fill_options_adapters;
#[path = "firmware_archive.rs"]
mod firmware_archive;
#[path = "firmware_controller.rs"]
mod firmware_controller;
#[path = "firmware_partial_commit.rs"]
mod firmware_partial_commit;
#[path = "firmware_session.rs"]
mod firmware_session;
#[path = "firmware_storage_lease.rs"]
mod firmware_storage_lease;
#[path = "firmware_transfer.rs"]
mod firmware_transfer;
#[path = "flip_actions.rs"]
mod flip_actions;
#[path = "flip_degenerate.rs"]
mod flip_degenerate;
#[path = "flip_geometry.rs"]
mod flip_geometry;
#[path = "frame_attempt.rs"]
mod frame_attempt;
#[path = "frame_attended_admission.rs"]
mod frame_attended_admission;
#[path = "frame_job.rs"]
mod frame_job;
#[path = "frame_job_actions.rs"]
mod frame_job_actions;
#[path = "frame_owner_session.rs"]
mod frame_owner_session;
#[path = "frame_position_session.rs"]
mod frame_position_session;
#[path = "frame_session.rs"]
mod frame_session;
#[path = "frame_transfer.rs"]
mod frame_transfer;
#[path = "framing.rs"]
mod framing;
#[path = "framing_actions.rs"]
mod framing_actions;
#[path = "framing_protocol.rs"]
mod framing_protocol;
#[path = "generators.rs"]
mod generators;
#[path = "guest_adapters.rs"]
mod guest_adapters;
#[path = "head_air_blocks.rs"]
mod head_air_blocks;
#[path = "identity.rs"]
mod identity;
#[path = "imported_group_duplicate_reply.rs"]
mod imported_group_duplicate_reply;
#[path = "info_operation.rs"]
mod info_operation;
#[path = "job_actions.rs"]
mod job_actions;
#[path = "job_archive.rs"]
mod job_archive;
#[path = "joined_frame_cut_session.rs"]
mod joined_frame_cut_session;
#[path = "layer_ordering.rs"]
mod layer_ordering;
#[path = "layer_ordering_adapters.rs"]
mod layer_ordering_adapters;
#[path = "layers.rs"]
mod layers;
#[path = "line_authoring.rs"]
mod line_authoring;
#[path = "line_path_frames.rs"]
mod line_path_frames;
#[path = "live_adapters.rs"]
mod live_adapters;
#[path = "mark_area_recovery_adapters.rs"]
mod mark_area_recovery_adapters;
#[path = "mark_area_store.rs"]
mod mark_area_store;
#[path = "material_catalogue.rs"]
mod material_catalogue;
#[path = "material_test_grid.rs"]
mod material_test_grid;
#[path = "mcp_resources.rs"]
mod mcp_resources;
#[path = "measure.rs"]
mod measure;
#[path = "native_arcs.rs"]
mod native_arcs;
#[path = "native_numeric_transforms.rs"]
mod native_numeric_transforms;
#[path = "native_selection_session.rs"]
mod native_selection_session;
#[path = "native_shape_creation.rs"]
mod native_shape_creation;
#[path = "nesting.rs"]
mod nesting;
#[path = "node_edit_adapters.rs"]
mod node_edit_adapters;
#[path = "object_state_adapters.rs"]
mod object_state_adapters;
#[path = "object_tree.rs"]
mod object_tree;
#[path = "object_view_and_fill.rs"]
mod object_view_and_fill;
#[path = "observed_frame_arguments.rs"]
mod observed_frame_arguments;
#[path = "off_bed_output.rs"]
mod off_bed_output;
#[path = "ordinary_process_admission.rs"]
mod ordinary_process_admission;
#[path = "output.rs"]
mod output;
#[path = "parity.rs"]
mod parity;
#[path = "path_ops_adapters.rs"]
mod path_ops_adapters;
#[path = "placement_evidence.rs"]
mod placement_evidence;
#[path = "placement_reads.rs"]
mod placement_reads;
#[path = "placement_setup_session.rs"]
mod placement_setup_session;
#[path = "planar_calibration.rs"]
mod planar_calibration;
#[path = "planar_job.rs"]
mod planar_job;
#[path = "playback.rs"]
mod playback;
#[path = "prepared_archive.rs"]
mod prepared_archive;
#[path = "prepared_view.rs"]
mod prepared_view;
#[path = "primitive_authoring.rs"]
mod primitive_authoring;
#[path = "process_preparation_conformance.rs"]
mod process_preparation_conformance;
#[path = "process_settings_patch.rs"]
mod process_settings_patch;
#[path = "process_settings_patch_adapters.rs"]
mod process_settings_patch_adapters;
#[path = "processing_clipboard.rs"]
mod processing_clipboard;
#[path = "processing_clipboard_adapters.rs"]
mod processing_clipboard_adapters;
#[path = "project_names.rs"]
mod project_names;
#[path = "properties.rs"]
mod properties;
#[path = "raster_core.rs"]
mod raster_core;
#[path = "raster_job.rs"]
mod raster_job;
#[path = "raster_preprocess.rs"]
mod raster_preprocess;
#[path = "raster_reflection.rs"]
mod raster_reflection;
#[path = "raster_scan.rs"]
mod raster_scan;
#[path = "raster_workflow.rs"]
mod raster_workflow;
#[path = "recovery_adapters.rs"]
mod recovery_adapters;
#[path = "rectangle_reflection.rs"]
mod rectangle_reflection;
#[path = "reflected_adapters.rs"]
mod reflected_adapters;
#[path = "reflected_document.rs"]
mod reflected_document;
#[path = "regional_framing.rs"]
mod regional_framing;
#[path = "reliability_adapter_documents.rs"]
mod reliability_adapter_documents;
#[path = "reliability_automatic_ordering_adapters.rs"]
mod reliability_automatic_ordering_adapters;
#[path = "reliability_project_persistence.rs"]
mod reliability_project_persistence;
#[path = "reliability_project_storage.rs"]
mod reliability_project_storage;
#[path = "rotation.rs"]
mod rotation;
#[path = "rounded_rectangles.rs"]
mod rounded_rectangles;
#[path = "runtime.rs"]
mod runtime;
#[path = "score.rs"]
mod score;
#[path = "score_document.rs"]
mod score_document;
#[path = "score_path.rs"]
mod score_path;
#[path = "shortcuts.rs"]
mod shortcuts;
#[path = "simulator_corpus.rs"]
mod simulator_corpus;
#[path = "singleton_group_controllers.rs"]
mod singleton_group_controllers;
#[path = "singleton_groups.rs"]
mod singleton_groups;
#[path = "snapping.rs"]
mod snapping;
#[path = "snapshots.rs"]
mod snapshots;
#[path = "stable_grouping.rs"]
mod stable_grouping;
#[path = "star_literal.rs"]
mod star_literal;
#[path = "startup_errors.rs"]
mod startup_errors;
#[path = "storage_schema_admission.rs"]
mod storage_schema_admission;
#[path = "studio_parity.rs"]
mod studio_parity;
mod support;
#[path = "svg_affine.rs"]
mod svg_affine;
#[path = "svg_ancestry_flow.rs"]
mod svg_ancestry_flow;
#[path = "svg_ancestry_parser.rs"]
mod svg_ancestry_parser;
#[path = "svg_arcs.rs"]
mod svg_arcs;
#[path = "svg_closed_subpaths.rs"]
mod svg_closed_subpaths;
#[path = "svg_diagnostics.rs"]
mod svg_diagnostics;
#[path = "svg_import.rs"]
mod svg_import;
#[path = "svg_import_flow.rs"]
mod svg_import_flow;
#[path = "svg_inkscape.rs"]
mod svg_inkscape;
#[path = "svg_metadata.rs"]
mod svg_metadata;
#[path = "svg_ordinary.rs"]
mod svg_ordinary;
#[path = "svg_physical_root_units.rs"]
mod svg_physical_root_units;
#[path = "svg_primitives.rs"]
mod svg_primitives;
#[path = "svg_rounded_shapes.rs"]
mod svg_rounded_shapes;
#[path = "svg_shoe_care_exports.rs"]
mod svg_shoe_care_exports;
#[path = "svg_smooth_commands.rs"]
mod svg_smooth_commands;
#[path = "svg_unitless_root_units.rs"]
mod svg_unitless_root_units;
#[path = "svg_upload_workflow.rs"]
mod svg_upload_workflow;
#[path = "svg_use.rs"]
mod svg_use;
#[path = "svg_use_adapters.rs"]
mod svg_use_adapters;
#[path = "svg_use_flow.rs"]
mod svg_use_flow;
#[path = "target_alignment.rs"]
mod target_alignment;
#[path = "target_alignment_adapters.rs"]
mod target_alignment_adapters;
#[path = "templates.rs"]
mod templates;
#[path = "text_adapters.rs"]
mod text_adapters;
#[path = "text_core.rs"]
mod text_core;
#[path = "text_processing.rs"]
mod text_processing;
#[path = "text_selection.rs"]
mod text_selection;
#[path = "trace_bitmap.rs"]
mod trace_bitmap;
#[path = "translation_precision.rs"]
mod translation_precision;
#[path = "ui_actions.rs"]
mod ui_actions;
#[path = "upload.rs"]
mod upload;
#[path = "upload_adapter_journey.rs"]
mod upload_adapter_journey;
#[path = "upload_preview_review.rs"]
mod upload_preview_review;
#[path = "upload_protocol.rs"]
mod upload_protocol;
#[path = "upload_session.rs"]
mod upload_session;
#[path = "upload_session_controls.rs"]
mod upload_session_controls;
#[path = "user_recipes_adapters.rs"]
mod user_recipes_adapters;
#[path = "vector_fill.rs"]
mod vector_fill;
#[path = "vector_import.rs"]
mod vector_import;
#[path = "vector_ordering.rs"]
mod vector_ordering;
#[path = "vector_ordering_engine.rs"]
mod vector_ordering_engine;
#[path = "whole_design_framing.rs"]
mod whole_design_framing;
#[path = "whole_frame_session.rs"]
mod whole_frame_session;
#[path = "xs_projects.rs"]
mod xs_projects;
