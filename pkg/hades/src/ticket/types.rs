use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aves::auth::AvesAuthError;
use aves::bus::DispatchContextError;
use aves::flow::{FlowDefinition, FlowError, FlowExecutionId, FlowId};
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use corv::{DiscussSessionId, DiscussSessionSetup};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::build_grants::BuildGrantDeny;
use super::build_targeting::{BuildDispatchRole, BuildOmission, RemoteBuildPhase};
use super::storage_error::TicketStorageError;
use crate::documents::{DocumentsError, StageWorkbook, UnresolvedSessionClass};
use crate::gate::GateError;
use crate::gate::GatePolicySelection;
use crate::labels::builds as labels;
use crate::labels::ticket as ticket_labels;
use crate::project::ProjectError;
use crate::tasks::{StageTaskSetup, TaskError};
use crate::workshop::WorkshopError;

/// The agent or team selected to lead an interactive session.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CapabilitySubject {
    Agent(String),
    Team(String),
}

/// Stable identities used when creating ticket sessions and default steps.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TicketSessionIdentity {
    Perform,
    Publish,
    Stage(u32),
}

impl TicketSessionIdentity {
    /// Non-translated identifier passed to the harness or stored in the ticket.
    pub fn stable_name(&self) -> String {
        match self {
            Self::Perform => "perform".to_owned(),
            Self::Publish => "publish".to_owned(),
            Self::Stage(number) => ["stage-", &number.to_string()].concat(),
        }
    }
}

/// The current ticket fact, independent of presentation wording.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CurrentFactText {
    Archived,
    SetupApproval,
    WorkFailed,
    Closed,
    Cancelling,
    Settling,
    ReviewBlocked,
    Approval,
    /// A reviewer quorum is still collecting votes; nothing is due from the user.
    WaitingForReviewers,
    Working,
    Waiting,
    LandingLost,
    LaunchFailed,
    LandingPending,
    /// The current phase's interactive session failed; reconnecting it carries the phase on.
    SessionDisconnected,
}

/// Why a historical ticket record has limited availability.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RecordNote {
    LandingMissing,
    LandingUnreadable,
    RootUnavailable,
    ObjectUnavailable,
    ChainUnavailable,
    ShapeUnavailable,
    Older,
    CaptureAbsent,
}

/// Reason a stage cannot advance or land.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LandingNote {
    Lost,
    HandoffPending,
    Required,
    LaunchFailed,
    External(String),
}

/// Origin and evidence limitations for a reopened ticket.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReopenReason {
    pub source: ReopenSource,
    pub dependency: Option<RecordNote>,
}

/// The source selected for reopening.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReopenSource {
    LandedCommit,
    ProjectHead,
    SchemaMissing,
    SchemaUnknown,
    RecordMissing,
    Legacy(String),
}

fn deserialize_reopen_reason<'de, D>(deserializer: D) -> Result<Option<ReopenReason>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    value
        .map(|value| match value {
            serde_json::Value::String(text) => Ok(ReopenReason {
                source: ReopenSource::Legacy(text),
                dependency: None,
            }),
            value => serde_json::from_value(value).map_err(serde::de::Error::custom),
        })
        .transpose()
}

/// Identity of a durable Ticket, distinct from Flow and fixture identities.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(transparent)]
pub struct TicketId(pub String);

/// The durable identity of a launched stage.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum StageLaunch {
    /// A regular child flow execution.
    Execution {
        #[schemars(with = "String")]
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
}

/// The project record referenced by a Ticket.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(transparent)]
pub struct ProjectId(pub String);

/// State of a directly executed build.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum BuildRunState {
    Running,
    Succeeded,
    Failed,
}

/// Stable category of a build failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum BuildFailure {
    NonZeroExit,
    Signaled,
    TimedOut,
    Cancelled,
    SpawnFailed,
    RunnerFailed,
    UnreachableWorkspace,
    InterruptedAtRestart,
    PhaseChanged,
    /// The build's log files could not be prepared.
    LogUnavailable,
    TargetUnavailable,
    TargetNotAuthorized,
    TransferFailed,
    PreparationFailed,
    OutcomeUnknown,
}

/// Default log directory relative to the live workspace.
pub const DEFAULT_BUILD_LOG_DIR: &str = ".tmp/build";

/// Resolve the run's stdout and stderr files in its configured log directory.
pub fn build_log_paths(workspace: &Path, log_dir: Option<&str>, run_id: Uuid) -> (PathBuf, PathBuf) {
    let dir = workspace.join(
        log_dir
            .filter(|dir| !dir.is_empty())
            .unwrap_or(DEFAULT_BUILD_LOG_DIR),
    );
    let id = run_id.to_string();
    (
        dir.join([id.as_str(), ".stdout"].concat()),
        dir.join([id.as_str(), ".stderr"].concat()),
    )
}

/// A durable build run and its result.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BuildRun {
    pub run_id: Uuid,
    pub ticket_id: Option<TicketId>,
    pub stage_number: Option<u32>,
    pub machine_id: String,
    pub workspace_identity: String,
    pub build_work_item_id: Uuid,
    pub build_name: String,
    pub state: BuildRunState,
    pub exit_code: Option<i32>,
    pub failure_category: Option<BuildFailure>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    #[serde(default)]
    pub source_machine_id: Option<String>,
    #[serde(default)]
    pub dispatch_role: Option<BuildDispatchRole>,
    #[serde(default)]
    pub remote_phase: Option<RemoteBuildPhase>,
    #[serde(default)]
    pub log_destination: Option<String>,
    #[serde(default)]
    pub output_complete: Option<bool>,
    #[serde(default)]
    pub omissions: Vec<BuildOmission>,
}

/// How a build run ended, or that it is still running, and where its logs are; never log content.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BuildResult {
    pub state: BuildRunState,
    pub exit_code: Option<i32>,
    pub failure_category: Option<BuildFailure>,
    pub stdout_path: PathBuf,
    pub stderr_path: PathBuf,
}

/// User approval of one named build in one linked phase.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BuildGrant {
    pub project_id: ProjectId,
    pub set_work_item_id: Uuid,
    #[schemars(with = "String")]
    pub phase_flow_id: FlowId,
    pub build_work_item_id: Uuid,
    pub created_at: i64,
}

/// A build the current phase is allowed to run.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildNameMatch {
    pub build_id: Uuid,
    pub name: String,
}

/// The ticket and project authorized for a publication execution.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PublicationContext {
    pub ticket_id: TicketId,
    pub project_id: ProjectId,
}

/// Configuration for the existing non-interactive agent actor.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfig {
    pub provider: String,
    pub agent: String,
    pub prompt: String,
    pub max_turns: Option<u64>,
    pub max_tool_calls: Option<u64>,
    pub timeout_seconds: Option<u64>,
    pub max_ticks: Option<u64>,
    pub max_duration_ms: Option<u64>,
    pub sluice_mcp_enabled: bool,
}

/// Configuration for an interactive session actor.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InteractiveConfig {
    pub provider: String,
    /// Only an explicitly selected subject supplies an assignment.
    #[serde(default)]
    pub subject: Option<CapabilitySubject>,
    /// Explicit session tooling, including independent native rule sources.
    #[serde(default)]
    pub tooling: corv::SessionLaunchConfig,
    /// Saved response to use as the initial prompt, if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_id: Option<Uuid>,
    /// Explicit settings for a chat started from the New Chat dialog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_chat: Option<NewChatLaunch>,
}

/// The installed harness and its explicit session setup, pinned to one chat.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NewChatLaunch {
    pub provider: String,
    pub choice: NewChatChoice,
}

/// Start from an installed Team or directly from its provider.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum NewChatChoice {
    Team(String),
    Provider(BTreeMap<String, String>),
}

impl NewChatLaunch {
    /// Convert the user's selection into the existing Corv launch contract.
    pub fn session_setup(&self) -> DiscussSessionSetup {
        match &self.choice {
            NewChatChoice::Team(leader_id) => DiscussSessionSetup::Team {
                leader_id: leader_id.clone(),
            },
            NewChatChoice::Provider(config_overrides) => DiscussSessionSetup::Provider {
                config_overrides: config_overrides.clone(),
            },
        }
    }
}

/// The accepted Workshop revision from which a child was captured.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopProvenance {
    pub adoption_id: Uuid,
    pub work_item_id: Uuid,
    pub revision: i64,
}

/// A stage's Flow source.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ChildSource {
    Referenced {
        #[schemars(with = "String")]
        flow_id: FlowId,
    },
    /// An immutable full child definition captured from accepted Workshop Work; never re-resolved.
    Pinned {
        definition: FlowDefinition,
        #[serde(default)]
        provenance: Option<WorkshopProvenance>,
    },
    Agent {
        config: AgentConfig,
    },
    Interactive {
        config: InteractiveConfig,
    },
}

/// Where a stage's flow runs.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum StageWorkspace {
    /// A separate copy with the full takeoff and landing, including `.config/yach.toml`.
    #[default]
    Agent,
    /// The project folder itself; takeoff and landing do nothing.
    User,
}

impl StageWorkspace {
    /// Agent workspaces are left out of stored definitions so older records still compare equal.
    pub(crate) fn is_agent(&self) -> bool {
        *self == Self::Agent
    }
}

/// The source recorded for an isolated stage.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StageTakeoffRecord {
    pub branch: Option<String>,
    pub commit: Option<String>,
    pub overridden: bool,
}

/// Optional choices made when approving a stage.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct StageApprovalRecord {
    pub(super) destination_override: Option<String>,
    pub(super) edited_commit_message: Option<String>,
}

/// Lifecycle of a merge-back attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MergeBackState {
    Pending,
    Running,
    FailedPreserved,
    Verified,
    Returned,
}

/// Completion of the separately recoverable cleanup.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) enum MergeBackCleanupStatus {
    NotStarted,
    Done,
}

/// Stable identities for refused merge-back attempts.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum MergeBackRefusal {
    CheckoutDirty,
    DirectMergeUnsafe,
    DirectMergeRefMoved,
    DirectMergeStateUnknown,
    ReleaseRefused,
    ResultMissing,
    ResultInvalid,
    StaleAttempt,
    ObjectMissing,
    DestinationMoved,
    DestinationMissing,
    OverrideMissing,
    SessionFailed,
    Cancelled,
    FlowFailed,
    FlowAborted,
    Unknown,
    ReleaseIdentityMismatch,
    ReleaseIntentMissing,
    ReleasePhaseTipMoved,
}

impl MergeBackRefusal {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::CheckoutDirty => "checkout_dirty",
            Self::DirectMergeUnsafe => "direct_merge_unsafe",
            Self::DirectMergeRefMoved => "direct_merge_ref_moved",
            Self::DirectMergeStateUnknown => "direct_merge_state_unknown",
            Self::ReleaseRefused => "release_refused",
            Self::ReleaseIdentityMismatch => "release_identity_mismatch",
            Self::ReleaseIntentMissing => "release_intent_missing",
            Self::ReleasePhaseTipMoved => "release_phase_tip_moved",
            Self::ResultMissing => "result_missing",
            Self::ResultInvalid => "result_invalid",
            Self::StaleAttempt => "stale_attempt",
            Self::ObjectMissing => "object_missing",
            Self::DestinationMoved => "destination_moved",
            Self::DestinationMissing => "destination_missing",
            Self::OverrideMissing => "override_missing",
            Self::SessionFailed => "session_failed",
            Self::Cancelled => "cancelled",
            Self::FlowFailed => "flow_failed",
            Self::FlowAborted => "flow_aborted",
            Self::Unknown => "unknown",
        }
    }

    pub(super) fn from_db_str(value: &str) -> Self {
        match value {
            "checkout_dirty" => Self::CheckoutDirty,
            "direct_merge_unsafe" => Self::DirectMergeUnsafe,
            "direct_merge_ref_moved" => Self::DirectMergeRefMoved,
            "direct_merge_state_unknown" => Self::DirectMergeStateUnknown,
            "release_refused" => Self::ReleaseRefused,
            "release_identity_mismatch" => Self::ReleaseIdentityMismatch,
            "release_intent_missing" => Self::ReleaseIntentMissing,
            "release_phase_tip_moved" => Self::ReleasePhaseTipMoved,
            "result_missing" => Self::ResultMissing,
            "result_invalid" => Self::ResultInvalid,
            "stale_attempt" => Self::StaleAttempt,
            "object_missing" => Self::ObjectMissing,
            "destination_moved" => Self::DestinationMoved,
            "destination_missing" => Self::DestinationMissing,
            "override_missing" | "merge_back_override_missing" => Self::OverrideMissing,
            "session_failed" => Self::SessionFailed,
            "cancelled" => Self::Cancelled,
            "flow_failed" | "Failed" => Self::FlowFailed,
            "flow_aborted" | "Aborted" => Self::FlowAborted,
            _ => Self::Unknown,
        }
    }

    pub(super) fn display(self) -> &'static str {
        match self {
            Self::CheckoutDirty => ticket_labels::MERGE_BACK_CHECKOUT_DIRTY,
            Self::DirectMergeUnsafe => ticket_labels::MERGE_BACK_CHECKOUT_DIRTY,
            Self::DirectMergeRefMoved => ticket_labels::DESTINATION_MOVED,
            Self::DirectMergeStateUnknown
            | Self::ReleaseRefused
            | Self::ReleaseIdentityMismatch
            | Self::ReleaseIntentMissing
            | Self::ReleasePhaseTipMoved => ticket_labels::UNKNOWN,
            Self::ResultMissing => ticket_labels::RESULT_MISSING,
            Self::ResultInvalid => ticket_labels::RESULT_INVALID,
            Self::StaleAttempt => ticket_labels::STALE_ATTEMPT,
            Self::ObjectMissing => ticket_labels::OBJECT_MISSING,
            Self::DestinationMoved => ticket_labels::DESTINATION_MOVED,
            Self::DestinationMissing => ticket_labels::DESTINATION_MISSING,
            Self::OverrideMissing => ticket_labels::OVERRIDE_MISSING,
            Self::SessionFailed => ticket_labels::SESSION_FAILED,
            Self::Cancelled => ticket_labels::CANCELLED,
            Self::FlowFailed => ticket_labels::FLOW_FAILED,
            Self::FlowAborted => ticket_labels::FLOW_ABORTED,
            Self::Unknown => ticket_labels::UNKNOWN,
        }
    }
}

/// Durable evidence and owned resources for one merge-back attempt.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct MergeBackRecord {
    pub(super) ticket_id: TicketId,
    pub(super) stage_number: u32,
    pub(super) attempt_id: Uuid,
    #[schemars(with = "Option<String>")]
    pub(super) flow_id: Option<FlowId>,
    #[schemars(with = "Option<String>")]
    pub(super) execution_id: Option<FlowExecutionId>,
    pub(super) worktree_id: Option<Uuid>,
    pub(super) worktree_path: Option<PathBuf>,
    #[serde(default)]
    pub(super) managed_parent: Option<PathBuf>,
    pub(super) destination: Option<String>,
    #[serde(default)]
    pub(super) destination_tip: Option<String>,
    pub(super) destination_pinned: bool,
    pub(super) phase_ref_oid: Option<String>,
    pub(super) state: MergeBackState,
    pub(super) terminal_evidence: Option<String>,
    pub(super) refusal_reason: Option<MergeBackRefusal>,
    pub(super) returned_commit: Option<String>,
    pub(super) returned_attempt_id: Option<Uuid>,
    #[serde(default)]
    pub(super) session_resolved_attempt_id: Option<Uuid>,
    #[serde(default)]
    pub(super) session_resolved_commit: Option<String>,
    #[serde(default)]
    pub(super) session_id: Option<corv::DiscussSessionId>,
    #[serde(default)]
    pub(super) session_failed: bool,
    pub(super) automated_session_id: Option<corv::DiscussSessionId>,
    pub(super) cleanup_status: MergeBackCleanupStatus,
}

fn default_merge_back_interpreter() -> String {
    "sh".to_owned()
}

/// User-configured command and agent for an optional stage return.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MergeBackConfig {
    pub enabled: bool,
    #[serde(default = "default_merge_back_interpreter")]
    pub interpreter: String,
    pub commands: Vec<String>,
    /// Provider hosting the configured recovery agent.
    #[serde(default)]
    pub provider: String,
    pub agent: String,
    /// The recovery agent is a team leader rather than a standalone agent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub team_leader: bool,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub config_overrides: std::collections::BTreeMap<String, String>,
    pub prompt: String,
}

/// Phase defaults for preparing a landing commit message.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CommitPreparation {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub instructions: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<CommitPreparationProvider>,
}

/// The provider, agent and provider option overrides of the preparation flow.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CommitPreparationProvider {
    pub provider: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub config_overrides: std::collections::BTreeMap<String, String>,
}

/// The stage pair is represented together, so it cannot omit its gate.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StageDefinition {
    /// User-chosen step name, such as `plan`; Yach fills one in at creation when unset.
    #[serde(default)]
    pub name: Option<String>,
    pub child: ChildSource,
    pub gate: GatePolicySelection,
    /// Task references for this stage.
    #[serde(default, rename = "todo")]
    pub task: StageTaskSetup,
    #[serde(default, skip_serializing_if = "StageWorkspace::is_agent")]
    pub workspace: StageWorkspace,
    /// The workbook entries this stage writes and reads; left out of stored definitions when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workbook: Option<Box<StageWorkbook>>,
    /// Global workbooks every task of this phase carries; left out of stored definitions when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub global_workbooks: Vec<Uuid>,
    /// The default review schema for this phase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_schema_id: Option<crate::reviews::ReviewSchemaId>,
    /// Optional return of the accepted phase to a chosen branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_back: Option<Box<MergeBackConfig>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_preparation: Option<Box<CommitPreparation>>,
}

/// A publication has a child Flow but no gate.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SequenceDefinition {
    Stage {
        stage: Box<StageDefinition>,
    },
    Publication {
        child: Box<ChildSource>,
        /// Step name; Yach fills in `publish` at creation when unset.
        #[serde(default)]
        name: Option<String>,
    },
}

impl SequenceDefinition {
    /// True for a stage that runs in the project folder with no takeoff or landing.
    pub fn user_workspace(&self) -> bool {
        matches!(self, Self::Stage { stage } if stage.workspace == StageWorkspace::User)
    }

    /// The step's name, falling back to the creation default for records stored before names existed.
    pub fn step_name(&self, stage_number: u32) -> String {
        match self {
            Self::Stage { stage } => stage
                .name
                .clone()
                .unwrap_or_else(|| TicketSessionIdentity::Stage(stage_number).stable_name()),
            Self::Publication { name, .. } => name
                .clone()
                .unwrap_or_else(|| TicketSessionIdentity::Publish.stable_name()),
        }
    }

    /// Trim the given step name, filling in the default when none was chosen.
    pub fn with_step_name(mut self, stage_number: u32) -> Self {
        let chosen = self
            .name_slot()
            .take()
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty());
        *self.name_slot() = chosen;
        let name = self.step_name(stage_number);
        *self.name_slot() = Some(name);
        self
    }

    fn name_slot(&mut self) -> &mut Option<String> {
        match self {
            Self::Stage { stage } => &mut stage.name,
            Self::Publication { name, .. } => name,
        }
    }

    /// The child source this entry runs.
    pub(crate) fn child(&self) -> &ChildSource {
        match self {
            Self::Stage { stage } => &stage.child,
            Self::Publication { child, .. } => child,
        }
    }
}

/// Portable, execution-free record of a closed ticket from another machine.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TicketHistoryRecord {
    pub id: TicketId,
    pub project_id: ProjectId,
    pub title: String,
    pub work_instruction: Option<String>,
    #[serde(default)]
    pub created_at: Option<i64>,
    #[serde(default)]
    pub closed_at: Option<i64>,
    pub close_reason: CloseReason,
    pub stages: Vec<TicketHistoryStage>,
}

/// The historical composition and terminal result of a single stage.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TicketHistoryStage {
    pub number: u32,
    pub step_name: String,
    pub definition_kind: TicketHistoryDefinitionKind,
    pub outcome: TicketHistoryOutcome,
    pub decision: Option<crate::gate::DecisionKind>,
}

/// Whether a historical entry was a stage or publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TicketHistoryDefinitionKind {
    Stage,
    Publication,
}

/// Terminal result retained without an execution identity.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TicketHistoryOutcome {
    Succeeded,
    Failed,
    Aborted,
    Cancelled,
    NeverStarted,
}

/// Result of importing one original ticket identity.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TicketHistoryImportResult {
    pub ticket_id: TicketId,
    pub outcome: TicketHistoryImportOutcome,
}

/// An existing ticket is never overwritten by an import.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TicketHistoryImportOutcome {
    Imported,
    AlreadyPresent,
    Rejected(TicketHistoryRejection),
}

/// Invalid historical data is rejected without creating a ticket.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TicketHistoryRejection {
    InvalidRecord,
    ProjectNotFound,
}

/// Outcome of a stage that was started.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum FinishedStage {
    Completed,
    OverrideSettled,
    Declined,
    /// An ungated publication ended unsuccessfully.
    Failed,
}

/// Persisted per-entry execution status.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum EntryStatus {
    Upcoming,
    Running,
    /// Flow rejected start and reconciliation found no execution.
    LaunchFailed,
    Finished {
        outcome: FinishedStage,
    },
    NeverStartedDeclined,
    /// Unstarted work closed by a ticket cancellation; no execution was ever created.
    NeverStartedCancelled,
}

/// Actual Project landing evidence, independent of gate policy.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum StageLandingState {
    Landed {
        record_location: String,
        has_work: bool,
        /// Commit of the landed work; the stage's commit fact until ref creation lands with landExecution.
        #[serde(default)]
        work_commit: Option<String>,
    },
    NotLanded {
        reason: Option<String>,
    },
    Unavailable,
}

/// Durable landing and gate evaluation for the stage's latest execution.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SequenceState {
    pub landing: StageLandingState,
    pub gate: crate::gate::GateEvaluation,
    /// The landing handoff is recorded but not yet confirmed by Project; the actor retries it.
    #[serde(default)]
    pub handoff_pending: bool,
}

/// Provider continuity is unknown after restart until Discuss reports readiness.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum InteractiveSessionState {
    UnknownInterrupted,
    Ready,
}

/// Durable delivery status for an interactive session's work instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum InstructionState {
    Ready,
    Claimed,
    Sent,
    Unknown,
}

impl InstructionState {
    pub(super) fn database_key(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Claimed => "claimed",
            Self::Sent => "sent",
            Self::Unknown => "unknown",
        }
    }
}

/// Persisted, non-stringly classification of a failed launch attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LaunchFailure {
    StartRejected,
    FlowOperation,
    Workspace,
    LandingUnavailable,
    Storage,
    InvalidStage,
    /// A claimed settle has no matching durable Flow execution.
    SettleExecutionMissing,
    /// The workspace's backing repository lost the stage's commits; its landing can never complete.
    LandingLost,
    /// The project's workspace setup has commands the user has not approved yet.
    SetupNotApproved,
    /// An approved workspace setup command failed before the phase started.
    SetupFailed,
}

/// Close reason is distinct from the status of the final child.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CloseReason {
    Completed,
    Published,
    Declined,
    Cancelled,
    /// The ungated publication ended unsuccessfully.
    PublicationFailed,
}

/// Durable Ticket lifecycle state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TicketState {
    Active,
    Closed {
        reason: CloseReason,
    },
    /// A cancel request is durably recorded; the id is the stable settlement claim identity.
    Cancelling {
        request_id: Uuid,
    },
}

/// User-facing approval policy for a stage.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalBehavior {
    NormalCompletion,
    Override,
}

/// A sequence entry and its distinct one-run Flow identities.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TicketEntry {
    pub stage_number: u32,
    pub definition: SequenceDefinition,
    pub status: EntryStatus,
    #[schemars(with = "Option<String>")]
    pub child_flow_id: Option<FlowId>,
    #[schemars(with = "Option<String>")]
    pub execution_id: Option<FlowExecutionId>,
    /// The durable interactive session identity for this stage, if one was started.
    pub session_id: Option<DiscussSessionId>,
    /// Live provider evidence, not inferred from the persisted session identity.
    #[serde(default)]
    pub session_state: Option<InteractiveSessionState>,
    /// Most recent launch failure, cleared when an execution is adopted.
    #[serde(default)]
    pub launch_failure: Option<LaunchFailure>,
    /// Last durable terminal evidence and gate evaluation.
    #[serde(default)]
    pub sequence_state: Option<SequenceState>,
    /// Explains when a reopened stage uses a Git ref instead of an earlier workspace record.
    #[serde(default, deserialize_with = "deserialize_reopen_reason")]
    pub reopen_reason: Option<ReopenReason>,
}

impl TicketEntry {
    /// Commit of the stage's landed work, when Project's landing evidence names one.
    pub fn landed_commit(&self) -> Option<&str> {
        match &self.sequence_state.as_ref()?.landing {
            StageLandingState::Landed { work_commit, .. } => work_commit.as_deref(),
            StageLandingState::NotLanded { .. } | StageLandingState::Unavailable => None,
        }
    }

    /// Whether a recorded landing handoff is still waiting for Project's confirmation.
    pub(crate) fn handoff_pending(&self) -> bool {
        self.sequence_state
            .as_ref()
            .is_some_and(|state| state.handoff_pending)
    }
}

/// Ticket-owned ordered shape and progress; a Ticket is not an Aves Flow.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Ticket {
    pub id: TicketId,
    pub project_id: ProjectId,
    /// Stable creation identity, when one was supplied.
    #[serde(default)]
    pub creation_key: Option<String>,
    /// Whether the first stage was created as a Just do it.
    #[serde(default)]
    pub just_do_it: bool,
    pub title: String,
    /// The full work instruction supplied when the ticket was created.
    #[serde(default)]
    pub work_instruction: Option<String>,
    /// User-assigned tags, in insertion order.
    #[serde(default)]
    pub tags: Vec<String>,
    pub state: TicketState,
    pub current_stage: u32,
    pub entries: Vec<TicketEntry>,
    /// Unix seconds when the ticket last closed; none while it is open.
    #[serde(default)]
    pub closed_at: Option<i64>,
}

/// The reserved first-touch ticket creation key: `onboarding.hello_world`.
pub const HELLO_WORLD_CREATION_KEY: &str = "onboarding.hello_world";

/// Whether the keyed Just do it has a live interactive session without a launch failure.
/// The caller must additionally match the ticket's project to the first-touch project.
pub fn hello_world_ready(ticket: &Ticket) -> bool {
    ticket.creation_key.as_deref() == Some(HELLO_WORLD_CREATION_KEY)
        && ticket.just_do_it
        && ticket.state == TicketState::Active
        && ticket.entries.iter().any(|entry| {
            entry.stage_number == 1
                && matches!(&entry.definition, SequenceDefinition::Stage { .. })
                && matches!(entry.session_state, Some(InteractiveSessionState::Ready))
                && entry.launch_failure.is_none()
                && entry.status != EntryStatus::LaunchFailed
        })
}

impl Ticket {
    /// The interactive session recorded by Ticket for the running current stage.
    pub fn current_interactive_session(&self) -> Option<DiscussSessionId> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.stage_number == self.current_stage)?;
        if entry.status != EntryStatus::Running
            || !matches!(
                &entry.definition,
                SequenceDefinition::Stage { stage } if !matches!(&stage.child, ChildSource::Agent { .. })
            )
        {
            return None;
        }
        entry.execution_id?;
        entry.session_id
    }

    /// The step name of one of this ticket's stages.
    pub(crate) fn step_name(&self, stage_number: u32) -> String {
        self.entries
            .iter()
            .find(|entry| entry.stage_number == stage_number)
            .map_or_else(
                || TicketSessionIdentity::Stage(stage_number).stable_name(),
                |entry| entry.definition.step_name(stage_number),
            )
    }

    /// `project | ticket | step` for a session working on one of this ticket's stages.
    pub(crate) fn stage_session_name(&self, project_name: &str, stage_number: u32) -> String {
        self.session_name(project_name, &self.step_name(stage_number))
    }

    pub(super) fn session_name(&self, project_name: &str, step: &str) -> String {
        [project_name, &self.title, step].join(" | ")
    }

    /// True when the active ticket's current stage is waiting for the user to approve workspace setup.
    pub fn setup_approval_due(&self) -> bool {
        self.state == TicketState::Active
            && self.entries.iter().any(|entry| {
                entry.stage_number == self.current_stage
                    && entry.execution_id.is_none()
                    && entry.launch_failure == Some(LaunchFailure::SetupNotApproved)
            })
    }

    /// True when the current stage's work can never land because its commits are gone.
    pub fn landing_lost(&self) -> bool {
        self.entries.iter().any(|entry| {
            entry.stage_number == self.current_stage && entry.launch_failure == Some(LaunchFailure::LandingLost)
        })
    }
}

/// The ticket phase a verified agent is working in, or why it is working in none.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum MyWork {
    /// The caller works in one ticket phase.
    Assigned(Box<AssignedWork>),
    /// The caller's session belongs to no ticket phase.
    Unassigned { class: UnresolvedSessionClass },
}

/// What an agent needs to orient itself in its ticket phase.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssignedWork {
    pub project_id: ProjectId,
    pub project_name: String,
    pub ticket_id: TicketId,
    pub ticket_title: String,
    pub ticket_state: TicketState,
    /// The instruction the ticket was created with, if any.
    pub work_instruction: Option<String>,
    /// The phase's identity within its ticket.
    pub stage_number: u32,
    pub phase_name: String,
    pub phase_status: EntryStatus,
    /// Whether this phase is the ticket's current one.
    pub current: bool,
    #[schemars(with = "Option<String>")]
    pub flow_id: Option<FlowId>,
    #[schemars(with = "Option<String>")]
    pub execution_id: Option<FlowExecutionId>,
    /// The folder the phase's session works in.
    pub workspace: Option<PathBuf>,
    /// Whether that folder is the user's project folder rather than a dedicated execution directory.
    pub project_folder: bool,
    /// Builds the user approved for this phase, runnable with `runBuild`.
    pub builds: Vec<ApprovedBuild>,
}

/// A build an agent may run in its phase.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApprovedBuild {
    #[serde(default)]
    pub questions: Vec<String>,
    pub build_id: Uuid,
    pub name: String,
}

/// Identity supplied to each child Flow's blackboard by the later launch protocol.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StageIdentity {
    pub ticket_id: TicketId,
    pub stage_number: u32,
}

/// Typed causes reported through the ticket shape failure boundary.
#[derive(Debug, Error)]
pub enum TicketShapeError {
    /// Shape file access failed.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// Arrow record construction failed.
    #[error("{0}")]
    Arrow(#[from] arrow::error::ArrowError),
    /// Parquet writing failed.
    #[error("{0}")]
    Parquet(#[from] parquet::errors::ParquetError),
    /// A blocking operation failed to join.
    #[error("{0}")]
    Join(#[from] tokio::task::JoinError),
    /// A stored execution identity was invalid.
    #[error("{0}")]
    Uuid(#[from] uuid::Error),
    /// A session operation failed.
    #[error("{0}")]
    Discuss(#[from] corv::DiscussError),
    /// Dispatching a session operation failed.
    #[error("{0}")]
    DiscussCall(#[from] GeneratedCallError<corv::DiscussError>),
    /// A gate operation failed.
    #[error("{0}")]
    Gate(#[from] GateError),
}

/// Private archive sections read independently of execution records.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedTicketSummary {
    pub ticket_id: TicketId,
    pub title: String,
    pub state: TicketState,
}

/// Private archive sections read independently of execution records.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedTicketDetail {
    pub detail: super::read_model::TicketDetail,
    pub fields: Vec<ArchivedField>,
    pub shapes: Vec<ArchivedShape>,
    pub reopen_history: Vec<ArchivedReopen>,
    pub provenance: Vec<ArchivedProvenance>,
    pub receipts: Vec<ArchivedReceipt>,
    pub tasks: Vec<ArchivedTask>,
    pub stage_plans: Vec<ArchivedStagePlan>,
    pub reviews: Vec<ArchivedReview>,
    pub builds: Vec<ArchivedBuild>,
    pub documents: Vec<ArchivedDocument>,
    pub gallery: Vec<ArchivedGalleryImage>,
    pub chats: Vec<ArchivedChat>,
}

/// An indexed artifact or an archive created before ticket-level artifacts existed.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ArchivedTicketRead {
    Artifact(Box<ArchivedTicketDetail>),
    Legacy,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedField {
    pub name: String,
    pub schema: serde_json::Value,
    pub value: serde_json::Value,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedShape {
    pub revision: i64,
    pub created_at: Option<i64>,
    pub shape: serde_json::Value,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedReopen {
    pub stage: u32,
    pub reason: String,
    pub created_at: Option<i64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedProvenance {
    pub stage: u32,
    pub takeoff_branch: Option<String>,
    pub takeoff_commit: Option<String>,
    pub branch_override: Option<String>,
    pub landing_destination_override: Option<String>,
    pub merge_back_destination: Option<String>,
    pub merge_back_outcome: Option<String>,
    pub returned_commit: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedReceipt {
    pub stage: u32,
    pub provider: String,
    pub destination: String,
    pub outcome: String,
    pub items: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedTask {
    pub id: String,
    pub stage: Option<u32>,
    pub title: String,
    pub fields: serde_json::Value,
    pub progress: String,
    pub dependencies: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedStagePlan {
    pub stage: u32,
    pub plan: serde_json::Value,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedReview {
    pub id: String,
    pub stage: Option<u32>,
    pub request: String,
    pub result: String,
    pub findings: serde_json::Value,
    pub attempts: serde_json::Value,
    pub created_at: i64,
    pub finalized_at: Option<i64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedBuild {
    pub id: String,
    pub stage: Option<u32>,
    pub name: String,
    pub outcome: String,
    pub exit_code: Option<i32>,
    pub started_at: i64,
    pub finished_at: i64,
    pub logs: Option<ArchivedLogAvailability>,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ArchivedLogAvailability {
    Present {
        stdout: Option<Vec<u8>>,
        stderr: Option<Vec<u8>>,
    },
    Absent {
        reason: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedDocument {
    pub id: String,
    pub title: String,
    pub versions: Vec<ArchivedDocumentVersion>,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedDocumentVersion {
    pub version: i64,
    pub content: Vec<u8>,
    pub created_at: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedGalleryImage {
    pub id: String,
    pub label: String,
    pub caption: String,
    pub image: Vec<u8>,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedChat {
    pub id: String,
    pub parent_id: Option<String>,
    pub recovery: bool,
    pub provider: String,
    pub session_metadata: serde_json::Value,
    pub messages: Vec<ArchivedChatEvent>,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ArchivedChatEvent {
    pub kind: ArchivedChatEventKind,
    pub position: i64,
    pub timestamp: Option<i64>,
    pub content: serde_json::Value,
    pub attachments: Vec<Vec<u8>>,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ArchivedChatEventKind {
    Message,
    ToolActivity,
    Question,
    Permission,
    ElicitationAnswer,
}

/// Failures validating or persisting a ticket and its immutable shape.
#[derive(Debug, Error, specta::Type)]
pub enum TicketError {
    /// Imported history cannot be resumed or changed as a live stage.
    #[error("{}", crate::labels::ticket::HISTORY_ONLY)]
    HistoryOnly,
    /// An indexed private archive could not be verified or read.
    #[error("{}", crate::labels::ticket_archive_artifact::INVALID)]
    ArchiveArtifactUnavailable,
    /// A private archive operation failed, retaining its internal cause.
    #[error("{}", crate::labels::ticket_archive_artifact::INVALID)]
    #[specta(skip)]
    ArchiveSource(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The tag is empty, too long, or contains a control character.
    #[error("{}", labels::INVALID_TAG)]
    InvalidTag,
    /// The ticket already has the maximum number of tags.
    #[error("{}", labels::TOO_MANY_TAGS)]
    TooManyTags,
    /// Caller identity or current phase evidence could not be verified.
    #[error("{}", labels::ATTRIBUTION_DENIED)]
    BuildAttributionDenied,
    /// A build run must identify exactly one selector.
    #[error("{}", crate::labels::builds::BUILD_SELECTOR_INVALID)]
    BuildSelectorInvalid,
    /// More than one granted build has the requested name.
    #[error("{}", crate::labels::builds::BUILD_NAME_AMBIGUOUS)]
    BuildNameAmbiguous(Vec<BuildNameMatch>),
    /// One or more required build answers were not supplied.
    #[error("{}", labels::missing_build_answers(.0))]
    BuildAnswersMissing(Vec<String>),
    /// Build answers did not match the current questions or contained invalid text.
    #[error("{}", labels::INVALID_BUILD_ANSWERS)]
    BuildAnswersInvalid,
    /// This interpreter does not support build parameters.
    #[error("{}", labels::UNSUPPORTED_BUILD_PARAMETERS)]
    BuildParametersUnsupported,
    /// No current running phase can receive a build.
    #[error("{}", labels::NO_RUN_CONTEXT)]
    BuildNoRunContext,
    /// The current workspace is unavailable.
    #[error("{}", labels::WORKSPACE_UNREACHABLE)]
    BuildWorkspaceUnreachable,
    /// The phase runs on another machine.
    #[error("{}", labels::PHASE_REMOTE)]
    BuildPhaseRemote,
    /// The phase changed during admission.
    #[error("{}", labels::PHASE_CHANGED)]
    BuildPhaseChanged,
    /// The active claim could not be read.
    #[error("{}", labels::CLAIM_UNAVAILABLE)]
    BuildClaimUnavailable,
    /// User project folders cannot be sent to remote targets.
    #[error("{}", labels::BUILD_REMOTE_USER_WORKSPACE)]
    BuildRemoteUserWorkspace,
    /// The target machine is not authorized.
    #[error("{}", labels::BUILD_TARGET_NOT_AUTHORIZED)]
    BuildTargetNotAuthorized,
    /// The target machine is unknown.
    #[error("{}", labels::BUILD_TARGET_UNKNOWN)]
    BuildTargetUnknown,
    /// The selected default is not permitted.
    #[error("{}", labels::BUILD_DEFAULT_NOT_PERMITTED)]
    BuildDefaultNotPermitted,
    /// Cancellation could not be confirmed.
    #[error("{}", labels::BUILD_CANCEL_UNCONFIRMED)]
    BuildCancelUnconfirmed,
    /// A prior remote run has an unknown outcome.
    #[error("{}", labels::BUILD_RUN_UNRESOLVED)]
    BuildRunUnresolved,
    /// The client has not announced remote build support.
    #[error("{}", labels::BUILD_CLIENT_UNSUPPORTED)]
    BuildClientUnsupported,
    /// The remote build context is invalid.
    #[error("{}", labels::INVALID_REMOTE_BUILD_CONTEXT)]
    InvalidRemoteBuildContext,
    /// A build authorization was denied.
    #[error(transparent)]
    #[specta(skip)]
    BuildGrant(#[from] BuildGrantDeny),
    /// Workshop could not resolve the current authorization facts.
    #[error("{}", labels::GRANT_LOOKUP_FAILED)]
    #[specta(skip)]
    BuildGrantLookup(#[source] Box<WorkshopError>),
    /// Task guidance rejected the ticket write.
    #[error(transparent)]
    #[specta(skip)]
    Task(#[from] TaskError),
    /// The caller's verified identity could not be resolved to a session.
    #[error("Your identity could not be verified.")]
    CallerUnverified,
    /// An origin was supplied more than once.
    #[error("A stage origin cannot appear more than once.")]
    DuplicateStageOrigin,
    /// The origin is not a stage of this ticket.
    #[error("That stage origin does not belong to this ticket.")]
    UnknownStageOrigin,
    /// The origin cannot be replaced.
    #[error("That stage origin cannot be replaced.")]
    FrozenStageOrigin,
    /// Origins require the revision captured with the draft.
    #[error("A stage origin requires the draft's shape revision.")]
    StageOriginRevisionRequired,
    /// The ticket shape changed after the draft was captured.
    #[error("The ticket's stages changed. Refresh the draft and try again.")]
    StaleStageShape,
    /// The flow is not the current final publication.
    #[error("Flow is not the current ticket publication")]
    NotPublication,
    /// The launch has adopted a different execution.
    #[error("Publication execution does not match its launch")]
    PublicationExecutionMismatch,
    /// The preceding stage has not settled successfully.
    #[error("The previous ticket phase has not settled successfully")]
    PublicationPreviousUnsettled,
    #[error("Could not open ticket storage.")]
    #[specta(skip)]
    Database(#[from] DatabaseError),
    #[error("Could not access ticket records.")]
    #[specta(skip)]
    Query(#[from] turso::Error),
    #[error("Could not dispatch the ticket request.")]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    #[error("Ticket authentication failed.")]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    #[error("Could not send the ticket request.")]
    ChannelSend {
        target_domain: String,
        operation: String,
        cause: String,
    },
    #[error("Could not receive the ticket response.")]
    ChannelRecv {
        target_domain: String,
        operation: String,
        cause: String,
    },
    /// Reading the ticket workbook failed.
    #[error("{}", ticket_labels::WORKBOOK_READ_FAILED)]
    #[specta(skip)]
    DocumentsRead(#[source] Box<DocumentsError>),
    #[error("A ticket requires at least one phase.")]
    StageRequired,
    #[error("Publication may appear only once, after all phases.")]
    PublicationPositionInvalid,
    /// A stage cannot safely receive the supplied work instruction.
    #[error("This phase cannot receive the work instruction.")]
    InstructionIneligible,
    /// A referenced stage became ineligible before composition.
    #[error("The referenced flow can no longer receive the work instruction.")]
    InstructionIneligibleAtComposition,
    /// The built-in Just do it phase set could not be read.
    #[error("The Just do it phase set could not be read.")]
    JustDoItSetUnavailable,
    /// A user-workspace stage runs in this machine's project folder.
    #[error("A phase that runs in your project folder must run on this machine.")]
    UserWorkspaceLocalOnly,
    /// The project's workspace setup needs the user's approval before the stage can launch.
    #[error("The project's workspace setup needs your approval first.")]
    SetupNotApproved,
    #[error("A ticket title is required.")]
    TitleRequired,
    /// The stage name is empty after trimming.
    #[error("A phase name is required.")]
    StageNameRequired,
    #[error("Ticket not found.")]
    NotFound,
    /// Archival is restricted to successfully completed or published tickets.
    #[error("Only completed or published tickets can be archived.")]
    ArchiveRequiresCompletion,
    /// The requested Project does not exist.
    #[error("Project not found.")]
    ProjectNotFound,
    /// No project slot has this identity.
    #[error("The project does not define this ticket slot.")]
    UnknownSlot,
    /// Project validation failed for a reason other than absence.
    #[error(transparent)]
    #[specta(skip)]
    ProjectValidation(Box<ProjectError>),
    #[error("Stored ticket data is invalid.")]
    #[specta(skip)]
    StoredData(#[from] serde_json::Error),
    #[error("Could not write the ticket shape record.")]
    #[specta(skip)]
    Shape(#[source] Box<TicketShapeError>),
    #[error("The ticket phase number is invalid.")]
    StageNumberInvalid,
    /// A stage is already claimed, started, or finished, or the shape changed concurrently.
    #[error("Started or finished phases cannot be changed; refresh the ticket and try again.")]
    StageFrozen,
    /// The gate or the latest reviewer attempt does not permit a retry.
    #[error("This review cannot be retried for the current gate.")]
    ReviewRetryNotAllowed,
    /// A persisted file review contains an invalid value.
    #[error("{}", ticket_labels::FILE_REVIEW_RECORD_INVALID)]
    FileReviewRecordInvalid,
    /// A submission's coverage and revision do not agree.
    #[error("{}", ticket_labels::FILE_REVIEW_SUBMISSION_INVALID)]
    FileReviewSubmissionInvalid,
    /// The messaging request is missing a required destination or duration.
    #[error("Choose a connection, provider, destination and positive duration for the approval request.")]
    MessagingRequestInvalid,
    /// The selected gate execution cannot receive a messaging request.
    #[error("This gate execution cannot receive an approval request.")]
    MessagingRequestNotAllowed,
    /// A closed ticket can only reopen with an interactive first stage.
    #[error("Reopening requires a new interactive phase.")]
    ReopenInteractiveRequired,
    /// More than one execution exists for a supposedly single-run child Flow.
    #[error("The phase has multiple executions and cannot be recovered safely.")]
    LaunchAmbiguous,
    /// A stage launch is already in flight for this ticket.
    #[error("The ticket phase is already launching.")]
    LaunchBusy,
    /// This machine has archived the owning project.
    #[error("{}", crate::labels::project::PROJECT_ARCHIVED)]
    ProjectArchived,
    /// The previous stage does not have a usable landed workspace.
    #[error("The previous phase has no available landed work.")]
    LandingRequired,
    /// Unresolved merge-back prevents the next isolated phase, publication, or closure.
    #[error("{}", labels::NEXT_PHASE_FENCED_BY_MERGE_BACK)]
    NextPhaseFencedByMergeBack,
    /// The selected takeoff branch no longer exists.
    #[error("{}", labels::TAKEOFF_BRANCH_MISSING)]
    TakeoffBranchMissing,
    /// The selected destination branch no longer exists.
    #[error("{}", labels::DESTINATION_BRANCH_MISSING)]
    DestinationBranchMissing,
    /// A reserved worktree pins the destination against replacement.
    #[error("{}", labels::DESTINATION_PINNED)]
    DestinationPinned,
    /// The merge-back result file was not produced.
    #[error("{}", labels::MERGE_BACK_RESULT_MISSING)]
    MergeBackResultMissing,
    /// The merge-back result file is invalid.
    #[error("{}", labels::MERGE_BACK_RESULT_INVALID)]
    MergeBackResultInvalid,
    /// The result or request belongs to an older merge-back attempt.
    #[error("{}", labels::MERGE_BACK_ATTEMPT_STALE)]
    MergeBackAttemptStale,
    /// A required merge-back Git object is missing.
    #[error("{}", labels::MERGE_BACK_OBJECT_MISSING)]
    MergeBackObjectMissing,
    /// The destination branch moved during merge-back.
    #[error("{}", labels::DESTINATION_TIP_MOVED)]
    DestinationTipMoved,
    /// The phase reference no longer matches its captured object ID.
    #[error("{}", labels::PHASE_REF_OID_MISMATCH)]
    PhaseRefOidMismatch,
    /// Only a failed merge-back attempt can be rerun.
    #[error("{}", labels::MERGE_BACK_NOT_FAILED)]
    MergeBackNotFailed,
    /// A readiness write arrived after its execution was fenced.
    #[error("{}", labels::COMMIT_MESSAGE_FENCED)]
    CommitMessageFenced,
    /// Approval requires terminal evidence for the exact child execution.
    #[error("The work isn't finished yet.")]
    WorkNotFinished,
    /// The requested approval does not identify the current stage's work.
    #[error("The approval no longer matches the current phase.")]
    ApprovalRunMismatch,
    /// A different landing decision was already settled for this execution.
    #[error("A different landing decision is already settled for this execution.")]
    LandingDispositionConflict,
    /// Explicit placement names a machine, and delegated execution is not available yet.
    #[error("This phase is assigned to another machine, and running it there isn't available yet.")]
    RemoteExecutionUnavailable,
    /// The chosen placement machine is not one this machine has paired with.
    #[error("That machine isn't paired with this one.")]
    PlacementMachineUnknown,
    /// The paired machines could not be checked before placing the stage.
    #[error("The paired machines couldn't be checked. Try again.")]
    PlacementMachineUnavailable,
    /// The project's committed base commit could not be read for a placement.
    #[error("The project's committed base couldn't be read, so this phase can't be placed on another machine.")]
    KnownBaseUnavailable,
    /// Gate policy or decision storage rejected the request.
    #[error(transparent)]
    #[specta(skip)]
    Gate(#[from] GateError),
    /// Flow rejected a start and reconciliation found no execution.
    #[error("The phase could not be started.")]
    #[specta(skip)]
    StartFailed(#[source] Box<FlowError>),
    /// A known session failure could not be recorded; interactive status is uncertain.
    #[error("A session failure could not be recorded; interactive phase status is uncertain.")]
    InteractiveFailureRecordingUnavailable,
    /// Session persistence failed with its original typed cause.
    #[error("Could not access the ticket session record.")]
    #[specta(skip)]
    Session(#[source] Box<TicketStorageError>),
    #[error("Expected ticket response {expected}, received {actual}.")]
    UnexpectedResponse { expected: String, actual: String },
}

impl From<TicketStorageError> for TicketError {
    fn from(error: TicketStorageError) -> Self {
        Self::Session(Box::new(error))
    }
}

impl TicketError {
    pub(super) fn archive_source(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self::ArchiveSource(Box::new(error))
    }

    pub(crate) fn rpc_code(&self) -> &'static str {
        match self {
            Self::HistoryOnly => "history_only",
            Self::ArchiveArtifactUnavailable | Self::ArchiveSource(_) => "archive_artifact_unavailable",
            Self::InvalidTag => "invalid_tag",
            Self::TooManyTags => "too_many_tags",
            Self::BuildAttributionDenied => "build_attribution_denied",
            Self::BuildSelectorInvalid => "build_selector_invalid",
            Self::BuildNameAmbiguous(_) => "build_name_ambiguous",
            Self::BuildAnswersMissing(_) => "build_answers_missing",
            Self::BuildAnswersInvalid => "build_answers_invalid",
            Self::BuildParametersUnsupported => "build_parameters_unsupported",
            Self::BuildNoRunContext => "build_no_run_context",
            Self::BuildWorkspaceUnreachable => "build_workspace_unreachable",
            Self::BuildPhaseRemote => "build_phase_remote",
            Self::BuildPhaseChanged => "build_phase_changed",
            Self::BuildClaimUnavailable => "build_claim_unavailable",
            Self::BuildRemoteUserWorkspace => "build_remote_user_workspace",
            Self::BuildTargetNotAuthorized => "build_target_not_authorized",
            Self::BuildTargetUnknown => "build_target_unknown",
            Self::BuildDefaultNotPermitted => "build_default_not_permitted",
            Self::BuildCancelUnconfirmed => "build_cancel_unconfirmed",
            Self::BuildRunUnresolved => "build_run_unresolved",
            Self::BuildClientUnsupported => "build_client_unsupported",
            Self::InvalidRemoteBuildContext => "invalid_remote_build_context",
            Self::BuildGrant(_) => "build_grant_denied",
            Self::BuildGrantLookup(_) => "build_grant_lookup_failed",
            Self::Task(error) => error.rpc_code(),
            Self::CallerUnverified => "caller_unverified",
            Self::DuplicateStageOrigin => "duplicate_stage_origin",
            Self::UnknownStageOrigin => "unknown_stage_origin",
            Self::FrozenStageOrigin => "frozen_stage_origin",
            Self::StageOriginRevisionRequired => "stage_origin_revision_required",
            Self::StaleStageShape => "stale_stage_shape",
            Self::NotPublication => "not_publication",
            Self::PublicationExecutionMismatch => "publication_execution_mismatch",
            Self::PublicationPreviousUnsettled => "publication_previous_unsettled",
            Self::Database(_) | Self::Query(_) => "database",
            Self::DispatchContext(_)
            | Self::Auth(_)
            | Self::ChannelSend { .. }
            | Self::ChannelRecv { .. }
            | Self::DocumentsRead(_) => "infrastructure",
            Self::StageRequired => "stage_required",
            Self::PublicationPositionInvalid => "publication_position_invalid",
            Self::InstructionIneligible => "instruction_ineligible",
            Self::InstructionIneligibleAtComposition => "instruction_ineligible_at_composition",
            Self::JustDoItSetUnavailable => "just_do_it_set_unavailable",
            Self::UserWorkspaceLocalOnly => "user_workspace_local_only",
            Self::SetupNotApproved => "setup_not_approved",
            Self::TitleRequired => "title_required",
            Self::StageNameRequired => "stage_name_required",
            Self::NotFound => "ticket_not_found",
            Self::ArchiveRequiresCompletion => "archive_requires_completion",
            Self::ProjectNotFound => "project_not_found",
            Self::UnknownSlot => "unknown_slot",
            Self::ProjectValidation(error) => error.rpc_code(),
            Self::StoredData(_) => "ticket_stored_data_invalid",
            Self::Shape(_) => "ticket_shape_failed",
            Self::StageNumberInvalid => "stage_number_invalid",
            Self::StageFrozen => "stage_frozen",
            Self::ReviewRetryNotAllowed => "review_retry_not_allowed",
            Self::FileReviewRecordInvalid => "file_review_record_invalid",
            Self::FileReviewSubmissionInvalid => "file_review_submission_invalid",
            Self::MessagingRequestInvalid => "messaging_request_invalid",
            Self::MessagingRequestNotAllowed => "messaging_request_not_allowed",
            Self::ReopenInteractiveRequired => "reopen_interactive_required",
            Self::LaunchAmbiguous => "launch_ambiguous",
            Self::LaunchBusy => "launch_busy",
            Self::ProjectArchived => "project_archived",
            Self::LandingRequired => "landing_required",
            Self::NextPhaseFencedByMergeBack => "next_phase_fenced_by_merge_back",
            Self::TakeoffBranchMissing => "takeoff_branch_missing",
            Self::DestinationBranchMissing => "destination_branch_missing",
            Self::DestinationPinned => "destination_pinned",
            Self::MergeBackResultMissing => "merge_back_result_missing",
            Self::MergeBackResultInvalid => "merge_back_result_invalid",
            Self::MergeBackAttemptStale => "merge_back_attempt_stale",
            Self::MergeBackObjectMissing => "merge_back_object_missing",
            Self::DestinationTipMoved => "destination_tip_moved",
            Self::PhaseRefOidMismatch => "phase_ref_oid_mismatch",
            Self::MergeBackNotFailed => "merge_back_not_failed",
            Self::CommitMessageFenced => "commit_message_fenced",
            Self::WorkNotFinished => "work_not_finished",
            Self::ApprovalRunMismatch => "approval_run_mismatch",
            Self::LandingDispositionConflict => "landing_disposition_conflict",
            Self::RemoteExecutionUnavailable => "remote_execution_unavailable",
            Self::PlacementMachineUnknown => "placement_machine_unknown",
            Self::PlacementMachineUnavailable => "placement_machine_unavailable",
            Self::KnownBaseUnavailable => "known_base_unavailable",
            Self::Gate(error) => error.rpc_code(),
            Self::StartFailed(_) => "launch_start_failed",
            Self::InteractiveFailureRecordingUnavailable => "interactive_failure_recording_unavailable",
            Self::Session(error) => error.rpc_code(),
            Self::UnexpectedResponse { .. } => "unexpected_response",
        }
    }
}

impl From<GeneratedCallError<TicketError>> for TicketError {
    fn from(error: GeneratedCallError<TicketError>) -> Self {
        match error {
            GeneratedCallError::DomainError(error) => error,
            GeneratedCallError::Authentication(error) => error.into(),
            GeneratedCallError::InputClosed => Self::ChannelSend {
                target_domain: "ticket".to_owned(),
                operation: "dispatch".to_owned(),
                cause: "Could not send the ticket request.".to_owned(),
            },
            GeneratedCallError::ReplyDropped => Self::ChannelRecv {
                target_domain: "ticket".to_owned(),
                operation: "dispatch".to_owned(),
                cause: "Could not receive the ticket response.".to_owned(),
            },
            GeneratedCallError::UnexpectedResponse { expected, actual } => Self::UnexpectedResponse {
                expected: expected.to_owned(),
                actual: actual.to_owned(),
            },
        }
    }
}
