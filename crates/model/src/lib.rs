//! Document model, geometry, text, import and project files shared by every layer.
pub mod alignment;
pub mod arrays;
pub mod bed_markers;
pub mod bed_photo;
pub mod clip_mask;
pub mod code;
pub mod composition;
pub mod compound;
pub mod corners;
pub mod curves;
pub mod design;
pub mod dxf_import;
pub mod engraving_geometry;
pub mod flip;
pub mod font_inventory;
pub mod generators;
pub mod handles;
pub mod history;
pub mod index;
pub mod io;
pub mod layer_ordering;
pub mod layers;
pub mod material_catalogue;
pub mod material_context;
pub mod material_test;
pub mod measure;
pub mod model;
mod native_arc;
mod native_curve_selector;
pub mod native_spaced;
pub mod native_uniform;
pub mod nesting;
pub mod node_edit;
pub mod object_state;
pub mod output;
pub mod path_edit;
pub mod path_ops;
pub mod pdf_import;
pub mod picture;
pub mod primitives;
pub mod project;
pub mod raster;
pub mod raster_preprocess;
pub mod recipe_library;
pub mod score;
pub mod session_reply;
pub mod snapping;
pub mod svg_import;
pub mod text;
pub mod text_variables;
pub mod trace;
pub mod trim;
pub mod vector_fill;
pub mod warp;
pub mod xs_import;

/// A domain error with a stable machine-readable code for the adapter wire.
/// Adapters show `code()` beside the `Display` message; match the code or the
/// variant, never the message text.
pub trait ErrorCode: std::error::Error {
    fn code(&self) -> &'static str;
}
