//! Aves-based application for reading and writing ... thoughtfully.

mod application;
mod application_runtime;
mod application_ui;
mod backend;
mod bridges;
mod chat_ui;
mod config_ui;
mod delivery_ui;
mod frontend;
#[cfg(feature = "qa")]
mod qa;
mod utils;

// re-exports for the binary
pub use application::run_yach;
pub use application_runtime::{Cli, Commands, run_version};
#[cfg(feature = "qa")]
pub use qa::run_qa;
pub use utils::error::YachError;
