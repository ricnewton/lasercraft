//! Virtual time for fake-peer tests: the peer moves the engine's clock past
//! protocol timers instead of waiting for them in real time.
use lasercraft::transport::{TransportRuntime, memory::MemoryNetwork, time::ManualTransportTime};
use std::{sync::Arc, thread, time::Duration};

/// The engine's transport over `network`, on a clock that moves only by [`pass`].
pub fn manual_runtime(
    network: &Arc<MemoryNetwork>,
) -> (TransportRuntime, Arc<ManualTransportTime>) {
    let clock = ManualTransportTime::new();
    let runtime = TransportRuntime {
        connector: network.connector(),
        time: clock.clone(),
    };
    (runtime, clock)
}

/// Let `duration` pass on the engine's clock, ten times faster than real time.
/// Small steps keep each poll turn (retired only if still running a second
/// later) shorter than the clock's jumps, as on a real clock.
pub fn pass(clock: &ManualTransportTime, duration: Duration) {
    const STEP: Duration = Duration::from_millis(100);
    let mut left = duration;
    while !left.is_zero() {
        let step = left.min(STEP);
        clock.advance(step);
        left -= step;
        thread::sleep(step / 10);
    }
}
