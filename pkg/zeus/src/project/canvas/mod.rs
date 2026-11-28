//! Foreground rendering of the backend-owned, theme-neutral canvas contract.

mod blocks;
mod diagram;
mod errors;
pub(crate) mod host;
mod markdown;
mod render;
mod session_block;

pub(crate) use blocks::{commit_lanes, graph_edges};
pub(crate) use render::{CanvasEvent, CanvasHost, CanvasView};
pub(crate) use session_block::{LiveSessionBuilder, OpenSession, SessionRouting};
