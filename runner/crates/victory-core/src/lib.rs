//! Shared plumbing for every VIctory crate and tool.
//!
//! * [`config`]: where the user's files live (never inside the repository).
//! * [`policy`]: the runtime half of rule #1, refusing to write
//!   game-derived data into the source tree.
//! * [`logging`]: one tracing setup for all binaries.
//! * [`pad`]: the keys of the keyboard's stand-in gamepad.

pub mod config;
pub mod context_hotkey;
pub mod context_ui;
pub mod script_hud;
pub mod drive_keys;
pub mod logging;
pub mod native_keys;
pub mod reviewed_keys;
pub mod wheel_keys;
pub mod pad;
pub mod policy;

pub use config::Config;
pub use policy::{PolicyError, ensure_outside_repo};
