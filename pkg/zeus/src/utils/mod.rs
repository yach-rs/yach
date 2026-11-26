//! Desktop plumbing the pages share: bus and bridge watchers, outside window requests, the notification
//! catalog and the host's keyboard notation.

pub(crate) mod bus_watch;
pub mod desktop_action;
pub(crate) mod host_os;
pub mod notification_catalog;
pub(crate) mod reviews;
mod vault_docs;

pub(crate) use vault_docs::{load_vault_tree, read_vault_document, search_vault_docs};
