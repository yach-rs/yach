//! Durable launch identity and authorization for delegated project work.

pub mod client;
pub(super) mod control;
pub mod launch;
pub(crate) mod results;
mod store;

pub(in crate::project) use store::{
    MaterializationRecord, find_by_execution, read_terminal_evidence, set_materialization_prepared,
    set_materialization_ready,
};
pub(crate) use store::{
    adopt_terminal, advance, authorize_record_reader, authorized_controllers, authorized_executors, create,
    ensure_machine_active, mark_machine_removed, read, read_by_flow, read_pack_grant, revoke_machine_readers,
    terminal_pending,
};

use aves::auth::MachineIssuerId;
use aves::flow::{FlowDefinition, FlowExecutionId, FlowExecutionStatus, FlowId, LifecycleCorrelation};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::application_ui::labels::project as labels;
use crate::project::ProjectError;

/// An immutable authorization to serve specific commit objects to one machine.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct TransferGrant {
    pub transfer_id: Uuid,
    pub requester: MachineIssuerId,
    pub authorized_wants: Vec<String>,
}

/// The owner and result policy of delegated work.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum DelegationPurpose {
    /// A ticket stage, including the legacy manifest behavior.
    #[default]
    Stage,
    /// A disposable Workshop trial.
    WorkshopTrial { trial_id: Uuid },
}

/// An immutable Context revision sent to a delegated stage.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct DelegatedContextSkill {
    pub work_item_id: String,
    pub revision: i64,
    pub skill_id: String,
    pub payload: crate::workshop::ContextPayload,
}

/// Context to materialize locally before starting the delegated session.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct DelegatedContext {
    pub leader_base: String,
    pub skills: Vec<DelegatedContextSkill>,
}

/// Frozen identity and prerequisites for exactly one delegated launch.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct DelegationManifest {
    #[serde(default)]
    pub purpose: DelegationPurpose,
    pub project_id: String,
    pub controller: MachineIssuerId,
    pub executor: MachineIssuerId,
    pub flow_id: FlowId,
    pub base_commit: String,
    pub definition: FlowDefinition,
    #[serde(default)]
    pub interactive_launch: Option<corv::SessionLaunchConfig>,
    #[serde(default)]
    pub interactive_subject: Option<crate::ticket::CapabilitySubject>,
    #[serde(default)]
    pub context: Option<DelegatedContext>,
    /// Display name for the executor's interactive session; not part of the launch identity.
    #[serde(default)]
    pub session_name: Option<String>,
    pub transfer_grants: Vec<TransferGrant>,
}

impl PartialEq for DelegationManifest {
    fn eq(&self, other: &Self) -> bool {
        self.purpose == other.purpose
            && self.project_id == other.project_id
            && self.controller == other.controller
            && self.executor == other.executor
            && self.flow_id == other.flow_id
            && self.base_commit == other.base_commit
            && self.definition == other.definition
            && self.interactive_subject == other.interactive_subject
            && self.context == other.context
            && serde_json::to_value(&self.interactive_launch).ok()
                == serde_json::to_value(&other.interactive_launch).ok()
            && self.transfer_grants == other.transfer_grants
    }
}
impl Eq for DelegationManifest {}

/// Durable phases. StartAttempted must be persisted before calling Flow start.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum DelegationPhase {
    Prepared,
    StartAttempted,
    /// Flow rejected the definition before beginning an execution.
    Failed,
    Running,
    Finished,
    Landed,
}

impl DelegationPhase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::StartAttempted => "start_attempted",
            Self::Failed => "failed",
            Self::Running => "running",
            Self::Finished => "finished",
            Self::Landed => "landed",
        }
    }

    fn parse(value: &str) -> Result<Self, DelegationError> {
        match value {
            "prepared" => Ok(Self::Prepared),
            "start_attempted" => Ok(Self::StartAttempted),
            "failed" => Ok(Self::Failed),
            "running" => Ok(Self::Running),
            "finished" => Ok(Self::Finished),
            "landed" => Ok(Self::Landed),
            _ => Err(DelegationError::Invalid),
        }
    }

    fn allows(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Prepared, Self::StartAttempted)
                | (Self::StartAttempted, Self::Running)
                | (Self::StartAttempted, Self::Failed)
                | (Self::Running, Self::Finished)
                | (Self::Finished, Self::Landed)
        )
    }
}

/// Persisted delegation and its adopted execution, if known.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct DelegationRecord {
    pub manifest: DelegationManifest,
    pub phase: DelegationPhase,
    pub execution_id: Option<FlowExecutionId>,
    pub record_read_revoked: bool,
    /// Result metadata is absent until the executor has published the result pack.
    #[serde(default)]
    pub result: Option<DelegationResult>,
    /// Terminal evidence for a disposable Workshop trial, without a result pack.
    #[serde(default)]
    pub trial_terminal: Option<DelegationTerminalEvidence>,
}

/// Immutable result pack identity, supplied by the executor after publication.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct DelegationResult {
    pub commit: String,
    pub transfer_id: Uuid,
    pub descriptor: crate::project::transfer::PublishedRepositoryPack,
    /// Older peers and migrated results may not yet have terminal evidence.
    #[serde(default)]
    pub terminal: Option<DelegationTerminalEvidence>,
}

/// The executor's durable first terminal observation for the delegated execution.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DelegationTerminalEvidence {
    pub flow_id: FlowId,
    pub execution_id: FlowExecutionId,
    pub status: FlowExecutionStatus,
    pub correlations: Vec<LifecycleCorrelation>,
}

impl DelegationTerminalEvidence {
    fn matches(&self, flow: FlowId, execution: FlowExecutionId) -> bool {
        self.flow_id == flow
            && self.execution_id == execution
            && matches!(
                self.status,
                FlowExecutionStatus::Succeeded | FlowExecutionStatus::Failed | FlowExecutionStatus::Aborted
            )
            && self
                .correlations
                .iter()
                .all(|correlation| correlation.flow_id == flow && correlation.flow_execution_id == execution)
    }
}

/// Parties bound to a persisted record-read authorization.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RecordReadGrant {
    pub(crate) controller: MachineIssuerId,
    pub(crate) executor: MachineIssuerId,
}

/// Pack authority derived only from the stored delegation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct AuthorizedPackGrant {
    pub(crate) project_id: String,
    pub(crate) authorized_wants: Vec<String>,
    pub(crate) recipient: MachineIssuerId,
}

/// Fail-closed journal outcomes.
#[derive(Debug, thiserror::Error)]
pub enum DelegationError {
    /// A project operation failed while accessing the journal.
    #[error(transparent)]
    Project(#[from] ProjectError),
    /// Journal data or a requested transition is invalid.
    #[error("{}", labels::PROJECT_QUERY_FAILED)]
    Invalid,
    /// An existing journal entry conflicts with the requested operation.
    #[error("{}", labels::PROJECT_QUERY_FAILED)]
    Conflict,
    /// The requested delegation or grant was not found.
    #[error("{}", labels::PROJECT_NOT_FOUND)]
    NotFound,
    /// The requester lacks authority for the journal operation.
    #[error("{}", labels::PROJECT_QUERY_FAILED)]
    Unauthorized,
    /// A machine involved in the operation has been removed.
    #[error("{}", labels::MACHINE_REMOVED)]
    MachineRemoved,
}
