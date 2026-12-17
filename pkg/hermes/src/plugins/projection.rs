//! Host-side plugin state shared by clients.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::labels;

use super::wire::{ChoiceLayer, CommandDescriptor, SpaceNode};

/// Lifecycle state of a registered plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginState {
    Off,
    Starting,
    Running,
    Failed(String),
    Incompatible { host: u32, plugin: u32 },
}

/// A declared claim and the number of sessions in which it wins.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimStatus {
    pub harness_command: String,
    pub winning_sessions: usize,
}

/// Command and its declared claim, if any.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginCommandStatus {
    pub command: CommandDescriptor,
    pub claim: Option<ClaimStatus>,
}

/// Management projection for a registered plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginStatus {
    pub id: String,
    pub path: String,
    pub name: Option<String>,
    pub enabled: bool,
    pub state: PluginState,
    pub harnesses: Vec<String>,
    pub commands: Vec<PluginCommandStatus>,
    pub has_space: bool,
    pub attached: usize,
}

/// A plugin's space for one session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginSpace {
    pub plugin_id: String,
    pub name: String,
    pub nodes: Vec<SpaceNode>,
}

/// A plugin's command for one session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginCommand {
    pub plugin_id: String,
    pub command: CommandDescriptor,
}

/// Winning plugin command for an advertised harness command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimWinner {
    pub harness_command: String,
    pub plugin_id: String,
    pub command_id: String,
}

/// Ordered session contributions and explicit winning claims.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPlugins {
    pub revision: u64,
    pub spaces: Vec<PluginSpace>,
    pub commands: Vec<PluginCommand>,
    pub winners: Vec<ClaimWinner>,
}

/// Captured invocation; no layer means direct execution already completed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureOutcome {
    pub plugin_id: String,
    pub command_id: String,
    pub layer: Option<ChoiceLayer>,
    pub generation: u64,
}

/// Captured invocation that failed and must not enter the queue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureFailure {
    pub plugin_id: String,
    pub command_id: String,
    pub message: String,
}

/// Only `NoMatch` may enter the ordinary harness queue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureResult {
    NoMatch,
    Captured(CaptureOutcome),
    Failed(CaptureFailure),
}

/// Failure to invoke a plugin contribution.
#[derive(Clone, Debug, Error, Serialize, Deserialize)]
pub enum PluginError {
    /// The plugin is unavailable.
    #[error("{}", labels::PLUGIN_UNAVAILABLE)]
    Unavailable,
    /// The contribution no longer belongs to the current generation.
    #[error("{}", labels::PLUGIN_STALE)]
    Stale,
    /// The plugin reported a failure.
    #[error("{label}: {0}", label = labels::PLUGIN_FAILED)]
    Failed(String),
}
