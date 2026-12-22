//! The ticket page and flyover, ticket creation, and their commands.

pub(crate) mod canvas_host;
pub(crate) mod commands;
mod context_reader;
mod context_wall;
pub(crate) mod continue_in;
mod files_diff;
mod files_feedback;
mod files_model;
mod files_overview;
mod files_review;
mod files_tree_map;
pub(crate) mod files_view;
pub(crate) mod flows_tab;
pub(crate) mod flyover;
pub(crate) mod just_do_it;
pub(crate) mod just_do_it_commands;
pub(crate) mod new_ticket;
pub(crate) mod page;
pub(crate) mod received_page;
pub(crate) mod review;
pub(crate) mod strip;
pub(crate) mod task_flyover;
pub(crate) mod tasks;
pub(crate) mod ticket_share;

pub(crate) use continue_in::{ContinueIn, WorkLocation};
pub(crate) use files_view::FilesView;
pub(crate) use flyover::{TicketFlyover, TicketFlyoverEvent};
pub(crate) use page::{TicketPage, TicketPageEvent};
pub(crate) use review::begin as begin_messaging_review;
