//! The peer pipe between two of the user's machines. `transport` carries it, `types` is the
//! call and feed wire both ends share, and each end has its half of both: `host_*` on the
//! machine that runs the work, `client_*` on the machine that follows it.

mod client_calls;
mod client_feeds;
mod host_calls;
mod host_feeds;
mod transport;
pub(crate) mod types;

pub use client_calls::PipeClient;
pub use client_feeds::{ChatLive, ConnectionPhase, HostSelection, SelectedHost, Snapshot};
pub use host_calls::{ChatWorkspaceFiles, list_chat_workspace_files, notify_review_finalized};
pub use transport::{ApplicationFrame, PeerProof, PipeAttempt, PipeBridge, PipeHostServices};
