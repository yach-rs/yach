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
mod enclave;
mod frontend;
mod gate;
mod profile_ui;
mod project;
mod publishing;
mod reports_ui;
mod terminal_ui;
mod ticket;
mod ticket_ui;
mod user;
mod utils;
mod workshop;
mod workshop_ui;

// re-exports for the binary
pub use application::run_yach;
pub use application_runtime::{Cli, Commands, run_version};
pub use gate::GateError;
pub use project::{
    DelegationClientError, DelegationError, FetchError, ProjectError, ReceiverPreparationError, TransferError,
    WorkspaceError,
};
pub use ticket::TicketError;
pub use utils::error::YachError;

#[cfg(feature = "qa")]
mod qa;
#[cfg(feature = "qa")]
pub use qa::run_qa;
