//! Vector import of untrusted files: the SVG design parser, the rectangle fast path and
//! the content-sniffing entry point that also reaches the DXF and PDF/AI importers.
#![no_main]
use libfuzzer_sys::fuzz_target;
use lasercraft::svg_import::{SvgUnitProfile, parse_vector_design};

fuzz_target!(|data: &[u8]| {
    let _ = lasercraft::svg_import::parse_svg_design(data);
    let _ = lasercraft::svg_import::parse_svg_rectangle(data);
    let _ = lasercraft::dxf_import::parse_dxf(data);
    let _ = parse_vector_design(data, SvgUnitProfile::Studio72);
});
