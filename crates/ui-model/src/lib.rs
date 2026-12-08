//! View models for the editor that do not depend on GPUI: which panels
//! exist, where each one sits and how big the docks are. The GPUI layer only
//! lays these out and turns pointer input into calls on them, so the layout
//! rules are tested here with plain unit tests and can be driven from the CLI
//! and MCP without a window.
pub mod device_connection;
pub mod framing;
pub mod history;
pub mod layers;
pub mod layout;
pub mod material;
pub mod objects;
pub mod panels;
pub mod process;
pub mod simulator;
pub mod text;
