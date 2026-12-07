//! Binary WebSocket envelope inspection and its CRC check on device replies.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = lasercraft::envelope::inspect(data);
    let _ = lasercraft::checksum::inspect(data);
});
