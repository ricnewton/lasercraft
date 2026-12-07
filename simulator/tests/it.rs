//! Simulator integration tests in one binary, against the runtime in-process
//! over in-memory streams. multi_adapter binds the fixed device port on dummy
//! links and starts the simulator process, so it stays a separate target.
mod device_info_settings;
mod device_settings_writes;
mod firmware_images;
mod frame_task_binding;
mod framing_adapter;
mod late_retirement;
mod legacy_air_observer;
mod local_wire_boundaries;
mod marking_circle_adapter;
mod memory_host;
mod operator_socket;
mod realtime_adapter;
mod repeat_jobs;
mod request_fault;
mod settings_read_hold;
mod support;
mod vendor_marking_adapter;
