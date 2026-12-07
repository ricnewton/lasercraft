//! Project files (JSON or ZIP container with raster assets) opened from disk.
#![no_main]
use lasercraft::{project::decode_project, text::FontRegistry};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let fonts = FontRegistry::standard();
    let _ = decode_project(data, &fonts);
});
