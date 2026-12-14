//! Processing, vector planning and planar job preparation above the document model.
use lasercraft_model::{
    ErrorCode, compound, curves, engraving_geometry, material_context, model, output, primitives,
    raster, raster_preprocess, score, vector_fill,
};
#[cfg(test)]
use lasercraft_model::{corners, design, text};

pub mod accessory_policy;
pub mod automatic_vector_mapping;
pub mod automatic_vector_ordering;
pub(crate) mod bed_clip;
mod cut_path;
pub mod foil;
pub mod framing;
pub mod job;
pub mod job_archive;
pub mod planar_calibration;
pub mod prepared_processing;
pub mod process_estimator;
pub mod processing;
pub mod raster_scan;
pub mod templates;
pub mod vector_ordering;
pub mod vector_planning;
