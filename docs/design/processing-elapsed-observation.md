# Observed processing elapsed time

The shared processing status optionally reports `elapsed` with `elapsed_ms` and basis `host_monotonic_since_first_working_including_pauses`. The enclosing status binds the observation to its attempt and connection epoch.

Elapsed starts at the first accepted working runtime observation. Prepared waiting and acknowledgement of Pause/Stop/Continue do not establish start or resume. Subsequent accepted polls advance the monotonic host duration, including pauses. Finished, stopped, interrupted, unknown status and monitor failures freeze the last observation at their observation time. No first working observation means no elapsed value, including a job that finishes between polls.

This is host observation duration. Poll latency, network interruption and unobserved transitions prevent treating it as machine execution time; simulator clock advancement is independent. It is neither a countdown nor an extrapolation from the narrow offline estimate. A new monitor starts with no elapsed observation and cannot inherit another attempt's clock.

CLI and MCP expose this through the existing shared `processing_status` operation. Sequential reads while active may differ because the monitor publishes newer observations. A terminal observation is stable across both adapters. No extra operation, device command or UI authority is added. GUI presentation requires its own reference/layout and native acceptance.

## Native presentation

The ordinary Processing page renders the supplied observation below the right-panel phase heading as `Elapsed: HH:MM:SS`, omitting it when absent. Unknown/error/interrupted observations use `Last elapsed`. Hours do not wrap at 24. The adapter owns no clock and cannot infer time for a replacement attempt. Optional Details explains the host-observation basis. Timing-only updates repaint without clearing command feedback; semantic status/attempt/epoch changes retire that feedback. This is an elapsed readout in the reference timing region; Studio countdown and estimated-time equivalence remain separate.
