//! Independent simulator: no dependency on the production application's codecs or state.
pub mod cli;
pub mod discovery;
pub mod host;
pub mod memory;
pub mod model;
pub mod observer;
pub mod operator;
mod operator_reply_hold;
#[cfg(any(test, all(target_os = "linux", feature = "desktop")))]
mod preview_work;
mod resource_diagnostics;
pub mod runtime;
pub mod toolpath;
#[cfg(all(target_os = "linux", feature = "desktop"))]
mod trace;
#[cfg(all(target_os = "linux", feature = "desktop"))]
pub mod ui;
pub mod wire;

#[cfg(all(target_os = "linux", feature = "desktop"))]
mod ui_preview_receipts;

#[cfg(any(test, all(target_os = "linux", feature = "desktop")))]
mod operator_work;
