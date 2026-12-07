//! Independent simulator: no dependency on the production application's codecs or state.
pub mod cli;
pub mod discovery;
pub mod host;
pub mod memory;
pub mod model;
pub mod observer;
pub mod operator;
mod operator_reply_hold;
#[cfg(any(test, feature = "desktop"))]
mod preview_work;
mod resource_diagnostics;
pub mod runtime;
pub mod toolpath;
#[cfg(feature = "desktop")]
mod trace;
#[cfg(feature = "desktop")]
pub mod ui;
pub mod wire;

#[cfg(feature = "desktop")]
mod ui_preview_receipts;

#[cfg(any(test, feature = "desktop"))]
mod operator_work;
