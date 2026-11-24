//! Trial execution and terminal policy.

use std::error::Error as StdError;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use async_trait::async_trait;
use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::{
    CreateFlowInput, CronTriggerConfig, FlowDefinition, FlowError, FlowExecutionId, FlowId, GetExecutionDetailInput,
    ListActiveExecutionsInput, ListTerminalExecutionsInput, StartInput, dispatch_create_flow,
    dispatch_get_execution_detail, dispatch_list_active_executions, dispatch_list_terminal_executions, dispatch_start,
};
use aves::utils::database::connect_database;
use chrono::Utc;
use croner::Cron;
use serde_json::{Value, json};
use thiserror::Error;
use tokio::sync::mpsc::Sender;
use turso::Connection;
use uuid::{Error as UuidError, Uuid};

use super::actor::Actor;
use super::apply::ApplyFailure;
use super::messages::WorkshopResponse;
use super::trials_context::{ContextFailure, ContextLaunch};
use super::types::{
    ComparisonOutcome, ContextPayload, RoomPayload, TrialBaseline, TrialRow, TrialSource, TrialStatus, WorkshopError,
};
use crate::project::delegation::DelegationRecord;
use crate::project::workspace::{
    HandedOverProjectRoot, WorkspaceCancelMode, WorkspaceError, WorkspaceIntentSource, WorkspaceOwner,
    WorkspaceOwnerKind,
};
use crate::project::{
    AcknowledgeDelegatedTrialInput, GetProjectInput as ProjectGetInput, LaunchDelegatedTrialInput, ProjectError,
    ProjectSudoService, ProjectWorkspaceIntent, ReadDelegatedTrialInput, SaveWorkspaceIntentInput,
    dispatch_get_project,
};
use crate::publishing::{OperationRecord, PublishingError};
use crate::ticket::ProjectId;
use crate::utils::database::open_local_db;

const LOAD_TRIAL: &str = include_str!("queries/load_trial_for_run.sql");
const CLAIM_TRIAL: &str = include_str!("queries/claim_trial.sql");
const UPDATE_EXECUTION: &str = include_str!("queries/update_trial_execution.sql");
const FAIL_TRIAL: &str = include_str!("queries/fail_trial.sql");
const FAIL_MISSING_TERRAIN_BASELINE: &str = include_str!("queries/fail_missing_terrain_baseline.sql");

#[derive(Clone, Debug)]
pub(super) struct TrialIntent {
    pub(super) flow_id: FlowId,
    pub(super) project_id: String,
    pub(super) source: WorkspaceIntentSource,
    pub(super) trial_id: String,
}

/// A failure while materializing a Context trial's skill or team, retaining the apply failure.
#[derive(Debug, Error)]
#[error("Workshop trial operation failed")]
pub(super) struct ContextMaterializationError(pub(super) ApplyFailure);

/// Failures from services and preparation steps used to run a trial.
#[derive(Debug, Error)]
pub(super) enum TrialRuntimeError {
    /// Flow creation or execution lookup failed with a Flow service error.
    #[error("Workshop trial operation failed")]
    Flow(#[from] FlowError),
    /// A project operation failed with a Project service error.
    #[error("Workshop trial operation failed")]
    Project(#[from] ProjectError),
    /// A publication operation failed with a Publishing service error.
    #[error("Workshop trial operation failed")]
    Publishing(#[from] PublishingError),
    /// A handed-over workspace root was invalid, as reported by Workspace.
    #[error("Workshop trial operation failed")]
    Workspace(#[from] WorkspaceError),
    /// A Workshop operation or trial persistence step failed with a Workshop error.
    #[error("Workshop trial operation failed")]
    Workshop(#[from] WorkshopError),
    /// Serializing trial data failed with a JSON error.
    #[error("Workshop trial operation failed")]
    Serialization(#[from] serde_json::Error),
    /// A recorded execution ID could not be parsed as a UUID.
    #[error("Workshop trial operation failed")]
    InvalidId(#[from] UuidError),
    /// The trial runtime does not provide the requested publication operation.
    #[error("Workshop trial operation failed")]
    Unavailable,
    /// Context preparation or session start failed, optionally retaining its underlying source.
    #[error("Workshop trial operation failed")]
    Context {
        failure: ContextFailure,
        #[source]
        source: Option<Box<dyn StdError + Send + Sync>>,
    },
    /// Context skill or team materialization failed with an apply failure.
    #[error("Workshop trial operation failed")]
    ContextMaterialization(#[source] ContextMaterializationError),
    /// Terrain baseline, project, or delegation work failed; the source may be unavailable.
    #[error("Workshop trial operation failed")]
    Terrain {
        rejected: bool,
        #[source]
        source: Option<Box<dyn StdError + Send + Sync>>,
    },
    /// Flow definitively refused the start; the trial fails without an execution.
    #[error("Workshop trial operation failed")]
    StartRejected(#[source] FlowError),
    /// The Flow start reply was lost or unavailable; reconciliation may find one execution.
    /// Otherwise the trial becomes uncertain and is never restarted.
    #[error("Workshop trial operation failed")]
    StartAmbiguous(#[source] FlowError),
}

impl TrialRuntimeError {
    pub(super) fn context<E: StdError + Send + Sync + 'static>(failure: ContextFailure, source: E) -> Self {
        Self::Context {
            failure,
            source: Some(Box::new(source)),
        }
    }

    fn terrain<E: StdError + Send + Sync + 'static>(rejected: bool, source: E) -> Self {
        Self::Terrain {
            rejected,
            source: Some(Box::new(source)),
        }
    }
}

// --- publication trial (subtask 06) ---
pub(super) struct PublicationExecution {
    pub(super) record: Value,
    pub(super) node_configuration: Option<Value>,
}

#[async_trait]
pub(super) trait TrialRuntime: Send + Sync {
    // --- context trial (subtask 06) ---
    async fn context_prepare(
        &self,
        _trial: Uuid,
        _payload: &ContextPayload,
    ) -> Result<ContextLaunch, TrialRuntimeError> {
        Err(TrialRuntimeError::Context {
            failure: ContextFailure::Unavailable,
            source: None,
        })
    }
    async fn context_start(
        &self,
        _launch: &ContextLaunch,
        _root: PathBuf,
    ) -> Result<corv::DiscussSessionId, TrialRuntimeError> {
        Err(TrialRuntimeError::Context {
            failure: ContextFailure::StartFailed,
            source: None,
        })
    }
    async fn terrain_definition(&self, _baseline: &TrialBaseline) -> Result<FlowDefinition, TrialRuntimeError> {
        Err(TrialRuntimeError::Terrain {
            rejected: false,
            source: None,
        })
    }
    async fn terrain_base(&self, _project: &str) -> Result<String, TrialRuntimeError> {
        Err(TrialRuntimeError::Terrain {
            rejected: false,
            source: None,
        })
    }
    async fn terrain_launch(&self, _input: LaunchDelegatedTrialInput) -> Result<DelegationRecord, TrialRuntimeError> {
        Err(TrialRuntimeError::Terrain {
            rejected: false,
            source: None,
        })
    }
    async fn terrain_read(&self, _id: Uuid, _executor: MachineIssuerId) -> Result<DelegationRecord, TrialRuntimeError> {
        Err(TrialRuntimeError::Terrain {
            rejected: false,
            source: None,
        })
    }
    async fn terrain_acknowledge(&self, _id: Uuid, _executor: MachineIssuerId) -> Result<(), TrialRuntimeError> {
        Err(TrialRuntimeError::Terrain {
            rejected: false,
            source: None,
        })
    }
    // --- publication trial (subtask 06) ---
    async fn publication_operations(&self, _project_id: &str) -> Result<Vec<OperationRecord>, TrialRuntimeError> {
        Err(TrialRuntimeError::Unavailable)
    }
    async fn publication_settings(
        &self,
        _provider: &str,
        _settings: Value,
    ) -> Result<Option<Value>, TrialRuntimeError> {
        Err(TrialRuntimeError::Unavailable)
    }
    async fn publication_execution(
        &self,
        _project_id: &str,
        _operation: &OperationRecord,
    ) -> Result<PublicationExecution, TrialRuntimeError> {
        Err(TrialRuntimeError::Unavailable)
    }
    async fn create_flow(&self, flow: FlowDefinition) -> Result<(), TrialRuntimeError>;
    async fn save_intent(&self, intent: TrialIntent) -> Result<(), TrialRuntimeError>;
    async fn start(&self, flow_id: FlowId, pulse: Value) -> Result<FlowExecutionId, TrialRuntimeError>;
    async fn list_active(&self, flow_id: FlowId) -> Result<Vec<FlowExecutionId>, TrialRuntimeError>;
    async fn list_terminal(&self, flow_id: FlowId) -> Result<Vec<FlowExecutionId>, TrialRuntimeError>;
    async fn project_root(&self, project_id: &str) -> Result<Option<HandedOverProjectRoot>, TrialRuntimeError>;
}

pub(super) struct BusTrialRuntime {
    config_dir: PathBuf,
    context: BusRpcContext,
    project: aves::runtime::ServiceReader<dyn ProjectSudoService>,
}

impl BusTrialRuntime {
    pub(super) fn new(
        config_dir: PathBuf,
        context: BusRpcContext,
        project: aves::runtime::ServiceReader<dyn ProjectSudoService>,
    ) -> Self {
        Self {
            config_dir,
            context,
            project,
        }
    }
}

#[async_trait]
impl TrialRuntime for BusTrialRuntime {
    // --- context trial (subtask 06) ---
    async fn context_prepare(&self, trial: Uuid, payload: &ContextPayload) -> Result<ContextLaunch, TrialRuntimeError> {
        let project = self
            .project
            .get()
            .ok_or(TrialRuntimeError::Context {
                failure: ContextFailure::Unavailable,
                source: None,
            })?
            .ensure_researcher_project(crate::project::EnsureResearcherProjectInput {
                room: super::types::WorkshopRoom::Context,
            })
            .await
            .map_err(|error| TrialRuntimeError::context(ContextFailure::Unavailable, error))?
            .project;
        let root = project
            .local_root()
            .map_err(|error| TrialRuntimeError::context(ContextFailure::Unavailable, error))?
            .to_path_buf();
        let sonya = crate::project::ensure_sonya_project(&self.config_dir)
            .await
            .map_err(|error| TrialRuntimeError::context(ContextFailure::Unavailable, error))?;
        let provider = crate::project::project_sonya_provider(&self.config_dir, &sonya.id)
            .await
            .map_err(|error| TrialRuntimeError::context(ContextFailure::Unavailable, error))?
            .filter(|value| !value.is_empty())
            .ok_or(TrialRuntimeError::Context {
                failure: ContextFailure::Unavailable,
                source: None,
            })?;
        let skill = super::context_materialize::ensure_trial_context_skill(&self.context, &trial.to_string(), payload)
            .await
            .map_err(|failure| TrialRuntimeError::ContextMaterialization(ContextMaterializationError(failure)))?;
        let leader = super::context_materialize::ensure_trial_context_team(&self.context, &trial.to_string(), &skill)
            .await
            .map_err(|failure| TrialRuntimeError::ContextMaterialization(ContextMaterializationError(failure)))?;
        Ok(ContextLaunch {
            project_id: project.id,
            root,
            provider,
            leader,
        })
    }

    async fn context_start(
        &self,
        launch: &ContextLaunch,
        root: PathBuf,
    ) -> Result<corv::DiscussSessionId, TrialRuntimeError> {
        let id = corv::DiscussSessionId::new();
        let jwt = self
            .context
            .jwt()
            .map_err(|error| TrialRuntimeError::context(ContextFailure::StartFailed, error))?;
        let sender = self
            .context
            .bus_sender()
            .map_err(|error| TrialRuntimeError::context(ContextFailure::StartFailed, error))?;
        corv::send_new_session(jwt, &sender, super::trials_context::session_input(launch, root, id))
            .await
            .map_err(|error| TrialRuntimeError::context(ContextFailure::StartFailed, error))?;
        Ok(id)
    }
    async fn terrain_definition(&self, baseline: &TrialBaseline) -> Result<FlowDefinition, TrialRuntimeError> {
        let id = Uuid::parse_str(&baseline.execution_id).map_err(|error| TrialRuntimeError::terrain(true, error))?;
        let detail = dispatch_get_execution_detail(
            &self.context,
            GetExecutionDetailInput {
                execution_id: FlowExecutionId(id),
            },
        )
        .await
        .map_err(|error| TrialRuntimeError::terrain(false, error))?
        .detail;
        if detail.execution.flow_id != baseline.flow_id {
            return Err(TrialRuntimeError::Terrain {
                rejected: true,
                source: None,
            });
        }
        Ok(detail.flow)
    }

    async fn terrain_base(&self, project: &str) -> Result<String, TrialRuntimeError> {
        let project = dispatch_get_project(
            &self.context,
            ProjectGetInput {
                project_id: project.to_owned(),
            },
        )
        .await
        .map_err(|error| TrialRuntimeError::terrain(false, error))?
        .project;
        let root = project
            .local_root()
            .map_err(|error| TrialRuntimeError::terrain(true, error))?
            .to_path_buf();
        tokio::task::spawn_blocking(move || {
            let repo = gix::open(root).map_err(|error| TrialRuntimeError::terrain(false, error))?;
            let head = repo
                .head_id()
                .map_err(|error| TrialRuntimeError::terrain(false, error))?;
            Ok(head.to_string())
        })
        .await
        .map_err(|error| TrialRuntimeError::terrain(false, error))?
    }

    async fn terrain_launch(&self, input: LaunchDelegatedTrialInput) -> Result<DelegationRecord, TrialRuntimeError> {
        self.project
            .get()
            .ok_or(TrialRuntimeError::Terrain {
                rejected: false,
                source: None,
            })?
            .launch_delegated_trial(input)
            .await
            .map(|output| output.record)
            .map_err(|error| TrialRuntimeError::terrain(matches!(error, ProjectError::NotFound), error))
    }

    async fn terrain_read(&self, id: Uuid, executor: MachineIssuerId) -> Result<DelegationRecord, TrialRuntimeError> {
        self.project
            .get()
            .ok_or(TrialRuntimeError::Terrain {
                rejected: false,
                source: None,
            })?
            .read_delegated_trial(ReadDelegatedTrialInput {
                delegation_id: id,
                executor,
            })
            .await
            .map(|output| output.record)
            .map_err(|error| TrialRuntimeError::terrain(false, error))
    }

    async fn terrain_acknowledge(&self, id: Uuid, executor: MachineIssuerId) -> Result<(), TrialRuntimeError> {
        self.project
            .get()
            .ok_or(TrialRuntimeError::Terrain {
                rejected: false,
                source: None,
            })?
            .acknowledge_delegated_trial(AcknowledgeDelegatedTrialInput {
                delegation_id: id,
                executor,
            })
            .await
            .map(|_| ())
            .map_err(|error| TrialRuntimeError::terrain(false, error))
    }
    // --- publication trial (subtask 06) ---
    async fn publication_operations(&self, project_id: &str) -> Result<Vec<OperationRecord>, TrialRuntimeError> {
        let tickets = crate::project::dispatch_list_project_tickets(
            &self.context,
            crate::project::ListProjectTicketsInput {
                project_id: project_id.to_owned(),
            },
        )
        .await?
        .ticket_ids;
        let mut operations = Vec::new();
        for ticket in tickets {
            operations.extend(
                crate::publishing::dispatch_list_outcomes(
                    &self.context,
                    crate::publishing::ListOutcomesInput {
                        ticket_id: crate::ticket::TicketId(ticket),
                    },
                )
                .await?
                .operations,
            );
        }
        Ok(operations)
    }
    async fn publication_settings(&self, provider: &str, settings: Value) -> Result<Option<Value>, TrialRuntimeError> {
        let result = crate::publishing::dispatch_check_provider_settings(
            &self.context,
            crate::publishing::CheckProviderSettingsInput {
                provider: provider.to_owned(),
                settings,
            },
        )
        .await?;
        if result.valid {
            Ok(result.node_configuration)
        } else {
            Ok(None)
        }
    }
    async fn publication_execution(
        &self,
        project_id: &str,
        operation: &OperationRecord,
    ) -> Result<PublicationExecution, TrialRuntimeError> {
        let result = crate::project::dispatch_open_execution_record(
            &self.context,
            crate::project::OpenExecutionRecordInput {
                project_id: project_id.to_owned(),
                flow_id: operation.flow_id,
                execution_id: operation.flow_execution_id,
            },
        )
        .await?;
        // The current Project job-record schema does not retain node configuration.
        Ok(PublicationExecution {
            record: serde_json::to_value(result.columns)?,
            node_configuration: None,
        })
    }
    async fn create_flow(&self, flow: FlowDefinition) -> Result<(), TrialRuntimeError> {
        dispatch_create_flow(&self.context, CreateFlowInput { flow })
            .await
            .map(|_| ())
            .map_err(Into::into)
    }

    async fn save_intent(&self, intent: TrialIntent) -> Result<(), TrialRuntimeError> {
        self.project
            .get()
            .ok_or(WorkshopError::ResearcherUnavailable)?
            .save_workspace_intent(SaveWorkspaceIntentInput {
                intent: ProjectWorkspaceIntent {
                    flow_id: intent.flow_id,
                    project_id: Some(ProjectId(intent.project_id)),
                    source: intent.source,
                    scope: None,
                    agent_identity: None,
                    team: None,
                    cancel_mode: WorkspaceCancelMode::Discard,
                    owner: Some(WorkspaceOwner {
                        kind: WorkspaceOwnerKind::WorkshopTrial,
                        reference: intent.trial_id,
                    }),
                    controller: None,
                    review_parent: None,
                },
                if_absent: false,
            })
            .await
            .map(|_| ())
            .map_err(Into::into)
    }

    async fn start(&self, flow_id: FlowId, pulse: Value) -> Result<FlowExecutionId, TrialRuntimeError> {
        dispatch_start(
            &self.context,
            StartInput {
                flow_id,
                pulse,
                automatic: false,
                invocation_kind: Default::default(),
            },
        )
        .await
        .map(|output| output.execution_id)
        .map_err(|error| match error {
            error @ (FlowError::ChannelRecv { .. } | FlowError::ResponseUnavailable) => {
                TrialRuntimeError::StartAmbiguous(error)
            }
            error => TrialRuntimeError::StartRejected(error),
        })
    }

    async fn list_active(&self, flow_id: FlowId) -> Result<Vec<FlowExecutionId>, TrialRuntimeError> {
        dispatch_list_active_executions(&self.context, ListActiveExecutionsInput {})
            .await
            .map(|output| {
                output
                    .executions
                    .into_iter()
                    .filter(|execution| execution.flow_id == flow_id)
                    .map(|execution| execution.execution_id)
                    .collect()
            })
            .map_err(Into::into)
    }

    async fn list_terminal(&self, flow_id: FlowId) -> Result<Vec<FlowExecutionId>, TrialRuntimeError> {
        dispatch_list_terminal_executions(&self.context, ListTerminalExecutionsInput {})
            .await
            .map(|output| {
                output
                    .executions
                    .into_iter()
                    .filter(|execution| execution.flow_id == flow_id)
                    .map(|execution| execution.execution_id)
                    .collect()
            })
            .map_err(Into::into)
    }

    async fn project_root(&self, project_id: &str) -> Result<Option<HandedOverProjectRoot>, TrialRuntimeError> {
        let project = dispatch_get_project(
            &self.context,
            ProjectGetInput {
                project_id: project_id.to_owned(),
            },
        )
        .await?
        .project;
        let path = project.local_root()?;
        HandedOverProjectRoot::new(Path::new(&path))
            .map(Some)
            .map_err(Into::into)
    }
}

#[cfg(test)]
mod runtime_error_tests {
    use std::error::Error;

    use aves::flow::FlowError;

    use super::{TrialExecutionFailure, TrialRuntimeError, TrialStatus};

    #[test]
    fn flow_failure_retains_source_and_projects_a_machine_code() {
        let error = TrialRuntimeError::Flow(FlowError::ResponseUnavailable);
        assert!(error.source().unwrap().is::<FlowError>());
        let failure = TrialExecutionFailure::new(TrialStatus::Failed, "flow_creation_failed", Some(error));
        assert!(matches!(failure.source.as_deref(), Some(TrialRuntimeError::Flow(_))));
        assert_eq!(failure.result()["reason"], "flow_creation_failed");
    }

    #[test]
    fn ambiguous_start_projects_only_stable_codes() {
        let error = TrialRuntimeError::StartAmbiguous(FlowError::ResponseUnavailable);
        let failure = TrialExecutionFailure::start(TrialStatus::Uncertain, "start_outcome_uncertain", error, None);
        assert!(matches!(
            failure.start.as_deref(),
            Some(TrialRuntimeError::StartAmbiguous(_))
        ));
        assert_eq!(failure.result()["code"], "start_outcome_uncertain");
        assert_eq!(failure.result()["reason"], "start_outcome_uncertain");
    }
}

impl Actor {
    pub(super) async fn run_trial(&self, trial_id: Uuid) -> Result<TrialRow, WorkshopError> {
        run_trial(
            &self.config_dir,
            self.trial_runtime.as_ref(),
            &self.broadcasts,
            trial_id,
        )
        .await
    }
}

pub(super) async fn run_trial(
    config_dir: &Path,
    runtime: &dyn TrialRuntime,
    broadcasts: &Sender<WorkshopResponse>,
    trial_id: Uuid,
) -> Result<TrialRow, WorkshopError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let row = load_trial(&connection, trial_id)
        .await?
        .ok_or(WorkshopError::NotFound)?;
    if row.status != TrialStatus::Pending {
        return Err(WorkshopError::InvalidTransition);
    }
    let payload = row.payload.clone();
    if matches!(&payload, RoomPayload::Terrain(_)) && row.baseline.is_none() {
        let result = serde_json::to_string(&json!({"reason": "missing_baseline"}))?;
        if connection
            .execute(FAIL_MISSING_TERRAIN_BASELINE, (trial_id.to_string(), result))
            .await?
            != 1
        {
            return Err(WorkshopError::InvalidTransition);
        }
        broadcast_trials_changed(broadcasts).await;
        return load_trial(&connection, trial_id)
            .await?
            .ok_or(WorkshopError::NotFound);
    }
    if let RoomPayload::Terrain(terrain) = &payload {
        super::trials_terrain::run(&connection, runtime, broadcasts, trial_id, &row, terrain).await?;
        return load_trial(&connection, trial_id)
            .await?
            .ok_or(WorkshopError::NotFound);
    }
    // --- context trial (subtask 06) ---
    if let RoomPayload::Context(context) = &payload {
        super::trials_context::run(&connection, runtime, broadcasts, trial_id, context).await?;
        return load_trial(&connection, trial_id)
            .await?
            .ok_or(WorkshopError::NotFound);
    }
    if let RoomPayload::Publication(payload) = payload {
        super::trials_publication::run(&connection, runtime, broadcasts, trial_id, row.source.as_ref(), payload)
            .await?;
        return load_trial(&connection, trial_id)
            .await?
            .ok_or(WorkshopError::NotFound);
    }
    let source = row.source.clone().ok_or(WorkshopError::InvalidInput)?;
    let (mut definition, pulse) = match payload {
        RoomPayload::Stages(payload) => match <[_; 1]>::try_from(payload.stages) {
            Ok([stage]) => (stage.child, Value::Null),
            Err(_) => return Err(WorkshopError::StageTrialNeedsOneStage),
        },
        RoomPayload::Tasks(payload) => (payload.definition, task_pulse(&payload.schedule)?),
        RoomPayload::Publication(_) | RoomPayload::Context(_) | RoomPayload::Terrain(_) => {
            return Err(WorkshopError::TrialRoomNotSupported);
        }
    };
    let flow_id = FlowId(Uuid::new_v4());
    definition.flow_id = flow_id;
    definition.revision = 1;
    definition.automatic_enabled = false;

    let changed = connection
        .execute(CLAIM_TRIAL, (trial_id.to_string(), flow_id.to_string()))
        .await?;
    if changed != 1 {
        return Err(WorkshopError::InvalidTransition);
    }
    broadcast_trials_changed(broadcasts).await;

    let project_id = trial_project_id(&source);
    let result = execute_trial(
        runtime,
        &connection,
        TrialExecution {
            trial_id,
            flow_id,
            definition,
            pulse,
            source,
            project_id,
        },
    )
    .await;
    if let Err(failure) = result {
        set_failed(&connection, trial_id, flow_id, failure.status, failure.result()).await?;
        broadcast_trials_changed(broadcasts).await;
    }
    load_trial(&connection, trial_id)
        .await?
        .ok_or(WorkshopError::NotFound)
}

struct TrialExecution {
    trial_id: Uuid,
    flow_id: FlowId,
    definition: FlowDefinition,
    pulse: Value,
    source: TrialSource,
    project_id: String,
}

/// Trial execution failure with its persisted status and reason, retaining runtime causes.
struct TrialExecutionFailure {
    status: TrialStatus,
    reason: &'static str,
    code: Option<&'static str>,
    source: Option<Box<TrialRuntimeError>>,
    start: Option<Box<TrialRuntimeError>>,
}

impl TrialExecutionFailure {
    fn new(status: TrialStatus, reason: &'static str, source: Option<TrialRuntimeError>) -> Self {
        Self {
            status,
            reason,
            code: None,
            source: source.map(Box::new),
            start: None,
        }
    }

    fn start(
        status: TrialStatus,
        code: &'static str,
        start: TrialRuntimeError,
        source: Option<TrialRuntimeError>,
    ) -> Self {
        Self {
            status,
            reason: "",
            code: Some(code),
            source: source.map(Box::new),
            start: Some(Box::new(start)),
        }
    }

    fn result(&self) -> Value {
        let _ = (&self.source, &self.start);
        if let Some(code) = self.code {
            json!({"code": code, "reason": code})
        } else {
            json!({"reason": self.reason})
        }
    }
}

async fn execute_trial(
    runtime: &dyn TrialRuntime,
    connection: &Connection,
    execution: TrialExecution,
) -> Result<(), TrialExecutionFailure> {
    let TrialExecution {
        trial_id,
        flow_id,
        definition,
        pulse,
        source,
        project_id,
    } = execution;
    runtime
        .create_flow(definition)
        .await
        .map_err(|error| TrialExecutionFailure::new(TrialStatus::Failed, "flow_creation_failed", Some(error)))?;
    let workspace_source = match source {
        TrialSource::RecordedLanding {
            flow_id, execution_id, ..
        } => WorkspaceIntentSource::RecordedLanding {
            flow_id,
            execution_id: FlowExecutionId(Uuid::parse_str(&execution_id).map_err(|error| {
                TrialExecutionFailure::new(TrialStatus::Failed, "invalid_recorded_execution", Some(error.into()))
            })?),
        },
        TrialSource::GitCommit { project_id, commit_id } => {
            let root = runtime
                .project_root(&project_id)
                .await
                .map_err(|error| {
                    TrialExecutionFailure::new(TrialStatus::Failed, "project_root_unavailable", Some(error))
                })?
                .ok_or_else(|| TrialExecutionFailure::new(TrialStatus::Failed, "project_root_unavailable", None))?;
            WorkspaceIntentSource::GitCommit { root, commit_id }
        }
        TrialSource::ProjectRoot { project_id } => {
            let root = runtime
                .project_root(&project_id)
                .await
                .map_err(|error| {
                    TrialExecutionFailure::new(TrialStatus::Failed, "project_root_unavailable", Some(error))
                })?
                .ok_or_else(|| TrialExecutionFailure::new(TrialStatus::Failed, "project_root_unavailable", None))?;
            WorkspaceIntentSource::Project { root }
        }
    };
    runtime
        .save_intent(TrialIntent {
            flow_id,
            project_id,
            source: workspace_source,
            trial_id: trial_id.to_string(),
        })
        .await
        .map_err(|error| TrialExecutionFailure::new(TrialStatus::Failed, "workspace_intent_failed", Some(error)))?;
    match runtime.start(flow_id, pulse).await {
        Ok(execution_id) => persist_execution(connection, trial_id, flow_id, execution_id).await,
        Err(start @ TrialRuntimeError::StartAmbiguous(_)) => {
            let active = match runtime.list_active(flow_id).await {
                Ok(active) => active,
                Err(error) => {
                    return Err(TrialExecutionFailure::start(
                        TrialStatus::Uncertain,
                        "execution_lookup_failed",
                        start,
                        Some(error),
                    ));
                }
            };
            let terminal = match runtime.list_terminal(flow_id).await {
                Ok(terminal) => terminal,
                Err(error) => {
                    return Err(TrialExecutionFailure::start(
                        TrialStatus::Uncertain,
                        "execution_lookup_failed",
                        start,
                        Some(error),
                    ));
                }
            };
            let mut executions = active.into_iter().chain(terminal).collect::<Vec<_>>();
            executions.sort_by_key(ToString::to_string);
            executions.dedup();
            if executions.len() == 1 {
                persist_execution(connection, trial_id, flow_id, executions[0]).await
            } else {
                Err(TrialExecutionFailure::start(
                    TrialStatus::Uncertain,
                    "start_outcome_uncertain",
                    start,
                    None,
                ))
            }
        }
        Err(error) => Err(TrialExecutionFailure::start(
            TrialStatus::Failed,
            "start_rejected",
            error,
            None,
        )),
    }
}

async fn persist_execution(
    connection: &Connection,
    trial_id: Uuid,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
) -> Result<(), TrialExecutionFailure> {
    let changed = connection
        .execute(
            UPDATE_EXECUTION,
            (trial_id.to_string(), execution_id.to_string(), flow_id.to_string()),
        )
        .await
        .map_err(|error| {
            TrialExecutionFailure::new(
                TrialStatus::Uncertain,
                "execution_persistence_failed",
                Some(WorkshopError::from(error).into()),
            )
        })?;
    if changed == 1 {
        Ok(())
    } else {
        Err(TrialExecutionFailure::new(
            TrialStatus::Uncertain,
            "execution_persistence_conflict",
            None,
        ))
    }
}

async fn set_failed(
    connection: &Connection,
    trial_id: Uuid,
    flow_id: FlowId,
    status: TrialStatus,
    result: Value,
) -> Result<(), WorkshopError> {
    let result = serde_json::to_string(&result)?;
    connection
        .execute(
            FAIL_TRIAL,
            (trial_id.to_string(), status.as_str(), result, flow_id.to_string()),
        )
        .await?;
    Ok(())
}

pub(super) async fn load_trial(connection: &Connection, trial_id: Uuid) -> Result<Option<TrialRow>, WorkshopError> {
    let mut rows = connection
        .query(LOAD_TRIAL, (trial_id.to_string(),))
        .await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    let payload = RoomPayload::decode(&row.get::<String>(1)?)?;
    Ok(Some(TrialRow {
        id: row.get(0)?,
        room: payload.room(),
        payload,
        payload_version: row.get(2)?,
        source: parse_optional(row.get(3)?)?,
        baseline: parse_optional(row.get(4)?)?,
        flow_id: row.get(5)?,
        execution_id: row.get(6)?,
        status: TrialStatus::from_db(&row.get::<String>(7)?)?,
        flow_outcome: parse_optional(row.get(8)?)?,
        comparison_outcome: parse_optional(row.get(9)?)?,
        result: parse_optional(row.get(10)?)?,
        observed: parse_optional(row.get(11)?)?,
        projected: parse_optional(row.get(12)?)?,
        attribution: parse_optional(row.get(13)?)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
    }))
}

fn parse_optional<T: serde::de::DeserializeOwned>(value: Option<String>) -> Result<Option<T>, WorkshopError> {
    value
        .map(|json| serde_json::from_str(&json))
        .transpose()
        .map_err(Into::into)
}

fn trial_project_id(source: &TrialSource) -> String {
    match source {
        TrialSource::RecordedLanding { project_id, .. }
        | TrialSource::GitCommit { project_id, .. }
        | TrialSource::ProjectRoot { project_id } => project_id.clone(),
    }
}

fn task_pulse(schedule: &str) -> Result<Value, WorkshopError> {
    let _: CronTriggerConfig =
        serde_json::from_value(json!({"cron": schedule})).map_err(|_| WorkshopError::InvalidTrialSchedule)?;
    if schedule.split_whitespace().count() != 5 {
        return Err(WorkshopError::InvalidTrialSchedule);
    }
    let cron = Cron::from_str(schedule).map_err(|_| WorkshopError::InvalidTrialSchedule)?;
    let mut after = Utc::now();
    let mut occurrences = Vec::with_capacity(10);
    for _ in 0..10 {
        let occurrence = cron
            .find_next_occurrence(&after, false)
            .map_err(|_| WorkshopError::InvalidTrialSchedule)?;
        occurrences.push(occurrence.to_rfc3339());
        after = occurrence;
    }
    Ok(json!({"simulatedOccurrences": occurrences}))
}

async fn broadcast_trials_changed(broadcasts: &Sender<WorkshopResponse>) {
    let _ = broadcasts.send(WorkshopResponse::TrialsChanged).await;
}

/// A non-comparative successful trial can be accepted immediately; comparison evidence is
/// required whenever a comparison outcome has been recorded.
pub fn trial_supports_acceptance(trial: &TrialRow) -> bool {
    trial.status == TrialStatus::Succeeded
        && match trial.comparison_outcome {
            Some(outcome) => outcome == ComparisonOutcome::Supports,
            None => trial.baseline.is_none(),
        }
}
