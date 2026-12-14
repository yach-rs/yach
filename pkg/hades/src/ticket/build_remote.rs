use std::collections::HashSet;
use std::path::{Path, PathBuf};

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::FlowExecutionId;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::utils::database::connect_database;
use tokio::{sync::mpsc, task::JoinSet};
use uuid::Uuid;

use crate::utils::database::open_local_db;

use super::actor::{Actor, OperationCompletion};
use super::build_grants::resolve_build;
use super::build_runs::{BuildExecution, PreparedBuild, available, resolve_build_steps};
use super::build_store;
use super::messages::{TicketBroadcast, TicketRequest, TicketRequestPayload, TicketResponse};
use super::shape;
use super::types::{BuildRun, BuildRunState, SequenceDefinition, TicketError, TicketId};

const DELEGATED_STAGE: &str = include_str!("queries/build_delegated_stage.sql");

impl Actor {
    pub(super) fn authorize_remote_build(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let TicketRequestPayload::AuthorizeRemoteBuild {
            delegation_id,
            execution_id,
            build_id,
            build_name,
        } = request.payload
        else {
            unreachable!()
        };
        let config = self.config_dir.clone();
        let context = self.bus_context.clone();
        operations.spawn(async move {
            let result = Self::authorize_executor_build(
                &config,
                &context,
                delegation_id,
                execution_id,
                build_id,
                build_name.as_deref(),
            )
            .await;
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }

    pub(super) fn start_executor_build_run(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
    ) {
        let config = self.config_dir.clone();
        let context = self.bus_context.clone();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let result = Self::prepare_executor(config, context, request.payload, broadcasts).await;
            OperationCompletion::Build(request.reply_to, Box::new(result))
        });
    }
}

async fn current_ticket(
    config: &Path,
    delegation_id: Uuid,
    execution_id: FlowExecutionId,
) -> Result<TicketId, TicketError> {
    let database = open_local_db(config).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(DELEGATED_STAGE, (delegation_id.to_string(), execution_id.to_string()))
        .await?;
    let row = rows
        .next()
        .await?
        .ok_or(TicketError::BuildAttributionDenied)?;
    let id = TicketId(row.get(0)?);
    if rows.next().await?.is_some() {
        return Err(TicketError::BuildAttributionDenied);
    }
    Ok(id)
}

impl Actor {
    /// Authorize an executor's build outside the Ticket mailbox.
    async fn authorize_executor_build(
        config: &Path,
        context: &BusRpcContext,
        delegation_id: Uuid,
        execution_id: FlowExecutionId,
        build_id: Option<Uuid>,
        build_name: Option<&str>,
    ) -> Result<TicketResponse, TicketError> {
        let ticket_id = current_ticket(config, delegation_id, execution_id).await?;
        let ticket = shape::read_ticket(config, &ticket_id, &HashSet::new()).await?;
        let entry = ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == ticket.current_stage)
            .ok_or(TicketError::BuildAttributionDenied)?;
        let SequenceDefinition::Stage { stage } = &entry.definition else {
            return Err(TicketError::BuildAttributionDenied);
        };
        let build_id = resolve_build(config, context, &ticket.project_id, &stage.child, build_id, build_name).await?;
        let build = available(context, &ticket, build_id).await?;
        Ok(TicketResponse::RemoteBuildAuthorized {
            build_id,
            build_name: build.name,
            steps: build.steps,
        })
    }

    /// Prepare an executor run outside the Ticket mailbox.
    async fn prepare_executor(
        config: PathBuf,
        context: BusRpcContext,
        payload: TicketRequestPayload,
        broadcasts: mpsc::Sender<TicketBroadcast>,
    ) -> Result<PreparedBuild, TicketError> {
        let TicketRequestPayload::ExecutorRunBuild {
            session_id,
            build_id,
            build_name,
            steps,
            answers,
            workspace,
            log_dir,
        } = payload
        else {
            unreachable!()
        };
        let steps = resolve_build_steps(steps, &answers)?;
        let workspace = tokio::fs::canonicalize(workspace)
            .await
            .map_err(|_| TicketError::BuildWorkspaceUnreachable)?;
        let identity = workspace
            .to_str()
            .ok_or(TicketError::BuildWorkspaceUnreachable)?
            .to_owned();
        let status = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
            .await
            .map_err(|_| TicketError::PlacementMachineUnavailable)?
            .status;
        let run = BuildRun {
            run_id: Uuid::new_v4(),
            ticket_id: None,
            stage_number: None,
            machine_id: MachineIssuerId::from(status.transport_identity.public_key()).to_string(),
            workspace_identity: identity,
            build_work_item_id: build_id,
            build_name,
            state: BuildRunState::Running,
            exit_code: None,
            failure_category: None,
            started_at: chrono::Utc::now().timestamp(),
            finished_at: None,
        };
        for _ in 0..3 {
            if build_store::claim(&config, &run, Some(session_id)).await? {
                let execution =
                    BuildExecution::for_executor(config, run.run_id, workspace, steps, log_dir.as_deref(), broadcasts);
                execution.announce().await;
                return Ok(PreparedBuild {
                    run,
                    execution: Some(execution),
                });
            }
            if let Some(existing) =
                build_store::active(&config, &run.machine_id, &run.workspace_identity, build_id).await?
            {
                return Ok(PreparedBuild {
                    run: existing,
                    execution: None,
                });
            }
        }
        Err(TicketError::BuildClaimUnavailable)
    }
}
