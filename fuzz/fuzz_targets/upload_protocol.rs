//! Upload socket stream assembly and reply classification. The first byte
//! picks how the rest is split into reads, so frames that straddle reads are
//! covered too.
#![no_main]
use lasercraft::upload_protocol::{
    CommandCorrelation, CommandKind, PacketAccumulator, SocketRole, classify_json_frame,
    is_file_heartbeat_reply,
};
use libfuzzer_sys::fuzz_target;

const KINDS: [CommandKind; 5] = [
    CommandKind::Negotiation,
    CommandKind::Config,
    CommandKind::FrameConfig,
    CommandKind::ProcessingStop,
    CommandKind::Abort,
];

fuzz_target!(|data: &[u8]| {
    let Some((&split, stream)) = data.split_first() else {
        return;
    };
    let chunk = usize::from(split).max(1);
    let mut accumulator = PacketAccumulator::default();
    for read in stream.chunks(chunk) {
        if accumulator.push(read).is_err() {
            return;
        }
        loop {
            match accumulator.pop_frame() {
                Ok(Some(frame)) => classify(&frame, split),
                Ok(None) => break,
                Err(_) => return,
            }
        }
    }
});

fn classify(frame: &[u8], selector: u8) {
    let expected = CommandCorrelation {
        transaction_id: u64::from(selector) + 1,
        kind: KINDS[usize::from(selector) % KINDS.len()],
    };
    for role in [SocketRole::Instruction, SocketRole::File] {
        let _ = is_file_heartbeat_reply(frame, role);
        let _ = classify_json_frame(frame, role, None, 1);
        let _ = classify_json_frame(frame, role, Some(expected), 1);
    }
}
