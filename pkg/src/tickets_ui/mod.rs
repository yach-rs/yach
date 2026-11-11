//! Retained ticket surfaces and their fixed frame.

mod canvas_host;
mod continue_in;
mod flyover;
mod frame;
pub(crate) mod just_do_it;
mod page;
mod project_view;
mod strip;

pub(crate) use continue_in::{ContinueIn, WorkLocation};
pub(crate) use flyover::{TicketFlyover, TicketFlyoverEvent};
pub(crate) use page::{TicketPage, TicketPageEvent};
pub(crate) use project_view::{ProjectView, ProjectViewEvent};
pub(crate) use strip::row_strip;
