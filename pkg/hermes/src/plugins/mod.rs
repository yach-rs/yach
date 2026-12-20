//! Host-side plugin protocol and projections.

mod contributions;
mod ingress;
mod placeholders;
mod projection;
mod registry;
mod service;
mod sessions;
mod supervisor;
mod wire;

pub use placeholders::{Piece, Placeholder, pieces, plain};
pub use projection::{
    CaptureFailure, CaptureOutcome, CaptureResult, ClaimStatus, ClaimWinner, PluginCommand, PluginCommandStatus,
    PluginError, PluginSpace, PluginState, PluginStatus, SessionPlugins,
};
pub use service::PluginService;
pub use wire::{ChoiceLayer, ChoiceOption, CommandDescriptor, Origin, PluginColor, SpaceNode, Tone};
