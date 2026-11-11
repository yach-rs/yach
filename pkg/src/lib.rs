//! Aves-based application for reading and writing ... thoughtfully.

mod application;
mod application_runtime;
mod application_ui;
mod backend;
mod bridges;
mod canvas_ui;
mod chat_ui;
mod config_ui;
mod dashboard_ui;
mod frontend;
mod gate;
mod project;
#[cfg(feature = "qa")]
mod qa;
mod ticket;
mod tickets_ui;
mod utils;

// re-exports for the binary
pub use application::run_yach;
pub use application_runtime::{Cli, Commands, run_version};
pub use gate::GateError;
pub use project::ProjectError;
#[cfg(feature = "qa")]
pub use qa::run_qa;
pub use ticket::TicketError;
pub use utils::error::YachError;
