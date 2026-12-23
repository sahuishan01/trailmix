//! Plugins for Trailmix: WebAssembly modules that add commands. See PLAN.md for the design.
//!
//! Everything a plugin can do is decided here, in the host: it only ever receives what its
//! manifest asked for and can only affect the app through a few checked actions.

mod host;
mod manifest;
mod runtime;

pub use host::{
    ColumnInfo, Context, Event, FAILURE_LIMIT, Host, MAX_COLUMN_PATHS, PluginInfo, Problem, Status,
    Via,
};
pub use manifest::{API_VERSION, Column, Manifest, Permission};
pub use runtime::{Action, FUEL_PER_CALL, MAX_MEMORY_BYTES, UiNode};
