//! Reusable offline verification harnesses; no physical networking fallback.
pub mod engine_harness;
pub mod evidence;

/// Independent oracles and native-journey mechanics shared by the
/// verification binaries and tests.
pub mod support {
    pub mod arc_model;
    pub mod canonical_transfer;
    pub mod capture;
    pub mod clipboard_transfer;
    pub mod conic_selector;
    pub mod native_journey;
    pub mod original_fixture;
    pub mod path_distance_reference;
    pub mod planned_transfer;
    pub mod private_fs;
    #[cfg(target_os = "linux")]
    pub mod private_qualification;
    pub mod spaced_model;
    pub mod transfer_archive;
    pub mod vector_output;
}

#[cfg(test)]
#[path = "engine_harness/session_tests.rs"]
mod session_tests;

#[cfg(test)]
#[path = "engine_harness/air_tests.rs"]
mod air_tests;

#[cfg(test)]
#[path = "engine_harness/clip_mask_tests.rs"]
mod clip_mask_tests;
#[cfg(test)]
#[path = "engine_harness/cut_options_tests.rs"]
mod cut_options_tests;
#[cfg(test)]
#[path = "engine_harness/fill_angle_tests.rs"]
mod fill_angle_tests;
#[cfg(test)]
#[path = "engine_harness/foil_tests.rs"]
mod foil_tests;
#[cfg(test)]
#[path = "engine_harness/layer_tests.rs"]
mod layer_tests;
#[cfg(test)]
#[path = "engine_harness/material_test_tests.rs"]
mod material_test_tests;
#[cfg(test)]
#[path = "engine_harness/nesting_tests.rs"]
mod nesting_tests;
#[cfg(test)]
#[path = "engine_harness/offset_fill_tests.rs"]
mod offset_fill_tests;

#[cfg(test)]
#[path = "engine_harness/marking_tests.rs"]
mod marking_tests;

#[cfg(test)]
#[path = "engine_harness/frame_tests.rs"]
mod frame_tests;

#[cfg(test)]
#[path = "engine_harness/document_tests.rs"]
mod document_tests;

#[cfg(test)]
#[path = "engine_harness/marking_sequences.rs"]
mod marking_sequences;

#[cfg(test)]
#[path = "engine_harness/air_binding_adversarial.rs"]
mod air_binding_adversarial;

#[cfg(test)]
#[path = "engine_harness/document_sequences.rs"]
mod document_sequences;

#[cfg(test)]
#[path = "engine_harness/object_tree_sequences.rs"]
mod object_tree_sequences;

#[cfg(test)]
#[path = "engine_harness/sheet_sequences.rs"]
mod sheet_sequences;
