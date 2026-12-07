//! The bounded newline-delimited record reader shared by the CLI and MCP
//! stdio adapters, followed by the JSON-RPC parse each record gets. The first
//! byte sets the reader's buffer size so records straddle buffer refills.
#![no_main]
use libfuzzer_sys::fuzz_target;
use std::io::BufReader;

fuzz_target!(|data: &[u8]| {
    let Some((&capacity, input)) = data.split_first() else {
        return;
    };
    let mut reader = BufReader::with_capacity(usize::from(capacity).max(1), input);
    let mut consumed = 0usize;
    while let Ok(Some(record)) = lasercraft::automation::read_record(&mut reader) {
        if let Ok(bytes) = record {
            assert!(bytes.len() <= lasercraft::automation::MAX_LINE_BYTES);
            consumed += bytes.len();
            let _ = serde_json::from_slice::<serde_json::Value>(&bytes);
        }
        assert!(consumed <= input.len());
    }
});
