//! Offline vector document model and operations shared by all front ends.
pub use lasercraft_model::ErrorCode;
pub use lasercraft_model::{
    alignment, arrays, bed_markers, bed_photo, clip_mask, code, composition, compound, corners,
    curves, design, dxf_import, engraving_geometry, flip, font_inventory, generators, handles,
    index, io, layer_ordering, layers, material_catalogue, material_context, material_test,
    measure, model, native_spaced, native_uniform, nesting, node_edit, object_state, output,
    path_edit, path_ops, pdf_import, picture, primitives, project, raster, raster_preprocess,
    recipe_library, score, snapping, svg_import, text, text_variables, trace, trim, vector_fill,
    warp, xs_import,
};
pub use lasercraft_plan::{
    accessory_policy, automatic_vector_mapping, automatic_vector_ordering, foil, framing, job,
    job_archive, planar_calibration, prepared_processing, process_estimator, processing,
    raster_scan, templates, vector_ordering, vector_planning,
};
pub use lasercraft_xtool::{
    accessory_settings, checksum, device_diagnostics, device_error, device_settings, envelope,
    file_transfer, firmware, firmware_update, frame_attempt, frame_job, frame_position,
    hardware_position, identity, marking, parity, placement_reads, runtime, transport, upload,
    upload_io, upload_protocol,
};

pub use lasercraft_xtool::{automatic_distance, evidence_sink};

pub mod automation;
pub mod command;
pub mod controller;
pub mod demo;
mod document_schema;
pub mod flip_bounds;

pub mod machine;
pub mod mark_area;
pub mod mark_area_recovery;
pub mod material_download;
pub mod material_provider;

pub mod mcp;

pub mod session;
pub use controller::Controller;

pub mod processing_clipboard;

pub mod device;

pub mod placement_evidence;

pub mod placement_setup;

pub mod ordinary_process_estimate;
pub mod process_preparation;

pub mod platform;
pub mod playback;

/// Private capture of one reviewed attempt, for qualification tooling only.
#[cfg(feature = "diagnostics")]
pub mod private_frame_evidence;
#[cfg(feature = "diagnostics")]
pub mod private_upload_evidence;
pub mod upload_attempt;

pub mod app_preferences;
pub mod keymap;
pub mod panels;

#[cfg(test)]
#[path = "../tests/vector_planning/native_oracle.rs"]
mod ordinary_vector_native_oracle;

pub mod clipboard;

pub mod application_storage;
pub mod recovery;

pub mod material_thumbnails;

pub mod device_discovery;
