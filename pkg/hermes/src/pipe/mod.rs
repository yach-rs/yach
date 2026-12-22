//! The peer pipe between two of the user's machines. `transport` carries it, `types` is the
//! call and feed wire both ends share, and each end has its half of both: `host_*` on the
//! machine that runs the work, `client_*` on the machine that follows it.

mod client_calls;
mod client_feeds;
mod host_calls;
mod host_feeds;
pub(crate) mod payloads;
mod repository;
pub(crate) mod terminal;
mod terminal_calls;
pub(crate) mod terminal_registry;
mod transport;
pub(crate) mod types;
pub mod workshop;

pub use client_calls::PipeClient;
pub use client_feeds::{ChatLive, ConnectionPhase, HostSelection, SelectedHost, Snapshot, TerminalLive};
pub use host_calls::{ChatWorkspaceFiles, list_chat_workspace_files, notify_review_finalized};
pub use transport::{ApplicationFrame, PeerProof, PipeAttempt, PipeBridge, PipeHostServices};
pub use workshop::BuildLinkBridge;
