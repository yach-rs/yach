//! Retained ticket surfaces and their fixed frame.

mod canvas_host;
mod continue_in;
mod flows_tab;
mod flyover;
mod frame;
pub(crate) mod just_do_it;
mod machine_row;
mod page;
pub(crate) mod placement_chooser;
mod project_canvas;
mod project_flyover;
mod project_terrain;
mod project_view;
mod review;
mod sonya_bar;
mod strip;
mod ticket_share;

pub(crate) use continue_in::{ContinueIn, WorkLocation};
pub(crate) use flyover::{TicketFlyover, TicketFlyoverEvent};
pub(crate) use page::{TicketPage, TicketPageEvent};
pub(crate) use project_flyover::{OPEN_PROJECT_FLYOVER_ID, ProjectFlyover, ProjectFlyoverEvent};
pub(crate) use project_view::{ProjectTab, ProjectView, ProjectViewEvent};
pub(crate) use review::begin as begin_messaging_review;
pub(crate) use strip::row_strip;
