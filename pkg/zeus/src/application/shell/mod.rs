mod app_row;
mod frame;
pub(crate) mod handoff;
mod interaction;
mod last_view;
mod navigation;
pub(crate) mod presentation;
mod status_bar;
pub(crate) mod view;
pub(crate) mod workspace;

pub(crate) mod services;

pub(crate) use app_row::WorkspaceChoice;
pub use services::UserInterfaceInputs;
pub(crate) use view::{YachUserInterface, open_target};
