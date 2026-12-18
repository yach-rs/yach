//! Yach's backend: the bus domains, their storage and the application facade every interface starts.

pub mod app;
pub mod coordination;
pub mod documents;
pub mod enclave;
pub mod gate;
#[expect(
    clippy::disallowed_macros,
    reason = "User-facing text formatting is centralized in the label catalogs"
)]
mod labels;
pub mod project;
pub mod publishing;
pub mod reviews;
pub mod tasks;
pub mod ticket;
pub mod user;
pub mod utils;
pub mod workshop;
