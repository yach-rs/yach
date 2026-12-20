//! Authenticated transport for builds in delegated execution workspaces.

use std::path::{Path, PathBuf};

use aves::auth::MachineIssuerId;
use aves::bus::RemoteOperationError;
use aves::flow::FlowExecutionId;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::utils::database::connect_database;
use tokio::task::JoinSet;
use uuid::Uuid;

use super::actor::Actor;
use super::delegation::{
    self, DelegationManifest, DelegationPhase, DelegationRecord, client::DelegationClientError, control,
};
use super::messages::{
    AuthorizeBuildRunInput, BuildRunAuthorizedOutput, ExecutorDelegation, GetProjectInput, ProjectRequest,
    ProjectRequestPayload, ProjectResponse, dispatch_get_project,
};
use super::types::{Project, ProjectError};
use super::workspace::{RootStore, WorkspaceError};
use crate::ticket::{AuthorizeRemoteBuildInput, BuildNameMatch, TicketError};
use crate::utils::database::open_local_db;
use crate::workshop::{BuildPayload, ROOM_PAYLOAD_VERSION, validate_build};

const LIST_EXECUTOR_RUNNING: &str = include_str!("delegation/queries/list_executor_running.sql");

impl Actor {
    async fn workspace(
        config: &Path,
        record: &DelegationRecord,
        execution: FlowExecutionId,
        project: &Project,
    ) -> Result<PathBuf, ProjectError> {
        let root = RootStore::new(config)
            .load_execution(record.manifest.flow_id, execution)
            .await?
            .ok_or(WorkspaceError::RootRecordNotFound)?;
        if root.project_root != project.local_root()? {
            return Err(WorkspaceError::CommitBackProjectMismatch.into());
        }
        Ok(root.mount_point)
    }

    async fn executor_delegations(
        config: &Path,
        local: &MachineIssuerId,
    ) -> Result<Vec<ExecutorDelegation>, ProjectError> {
        let database = open_local_db(config).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_EXECUTOR_RUNNING, (serde_json::to_string(local)?,))
            .await?;
        let mut delegations = Vec::new();
        while let Some(row) = rows.next().await? {
            let manifest: DelegationManifest = serde_json::from_str(&row.get::<String>(1)?)?;
            if &manifest.executor != local {
                return Err(ProjectError::PeerIdentityMismatch);
            }
            delegations.push(ExecutorDelegation {
                delegation_id: Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::TaskDataInvalid)?,
                execution_id: serde_json::from_str(&row.get::<String>(2)?)?,
                controller: manifest.controller,
                project_id: manifest.project_id,
            });
        }
        Ok(delegations)
    }

    pub(super) async fn spawn_remote_build(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let config = self.config_dir.clone();
        let context = self.context.clone();
        let tickets = self.tickets.clone();
        let peer = self.delegation_peer.clone();
        reads.spawn(async move {
            let result = async {
                match request.payload {
                    ProjectRequestPayload::ListExecutorDelegations {} => {
                        let local = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
                            .await
                            .map_err(|_| ProjectError::RemoteUnavailable)?
                            .status
                            .transport_identity;
                        let delegations = Self::executor_delegations(&config, &local).await?;
                        Ok(ProjectResponse::ExecutorDelegationsListed { delegations })
                    }
                    ProjectRequestPayload::RequestBuildAuthorization {
                        delegation_id,
                        execution_id,
                        build_id,
                        build_name,
                        session_id,
                        answers,
                        target,
                    } => {
                        let local = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
                            .await
                            .map_err(|_| ProjectError::RemoteUnavailable)?
                            .status
                            .transport_identity;
                        let record = delegation::read(&config, delegation_id)
                            .await
                            .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?
                            .ok_or(ProjectError::NotFound)?;
                        if record.manifest.executor != local
                            || record.execution_id != Some(execution_id)
                            || record.phase != DelegationPhase::Running
                        {
                            return Err(ProjectError::PeerIdentityMismatch);
                        }
                        let project = dispatch_get_project(
                            &context,
                            GetProjectInput {
                                project_id: record.manifest.project_id.clone(),
                            },
                        )
                        .await?
                        .project;
                        let workspace = Self::workspace(&config, &record, execution_id, &project).await?;
                        let controller = record.manifest.controller;
                        let peer = peer.as_ref().ok_or_else(|| {
                            ProjectError::RemoteBuildTransport(Box::new(DelegationClientError::RemoteUnavailable))
                        })?;
                        let output: BuildRunAuthorizedOutput = peer
                            .call(
                                controller,
                                "authorizeBuildRun",
                                AuthorizeBuildRunInput {
                                    requester: local,
                                    delegation_id,
                                    execution_id,
                                    build_id,
                                    build_name,
                                    session_id,
                                    answers,
                                    target,
                                },
                            )
                            .await
                            .map_err(build_authorization_error)?;
                        let resolved_id = match (build_id, output.build_id) {
                            (Some(requested), Some(resolved)) if requested != resolved => {
                                return Err(ProjectError::TaskDataInvalid);
                            }
                            (requested, resolved) => resolved
                                .or(requested)
                                .ok_or(ProjectError::TaskDataInvalid)?,
                        };
                        validate_build(&BuildPayload {
                            payload_version: ROOM_PAYLOAD_VERSION,
                            name: output.build_name.clone(),
                            steps: output.steps.clone(),
                        })
                        .map_err(|_| ProjectError::TaskDataInvalid)?;
                        Ok(ProjectResponse::BuildAuthorizationGranted {
                            build_id: resolved_id,
                            build_name: output.build_name,
                            steps: output.steps,
                            workspace,
                            log_dir: project.build_log_dir,
                            admission: output.admission,
                            existing_run_id: output.existing_run_id,
                        })
                    }
                    ProjectRequestPayload::AuthorizeBuildRun {
                        requester,
                        delegation_id,
                        execution_id,
                        build_id,
                        build_name,
                        session_id,
                        answers,
                        target,
                    } => {
                        let local = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
                            .await
                            .map_err(|_| ProjectError::RemoteUnavailable)?
                            .status
                            .transport_identity;
                        let record = control::read(&config, &local, delegation_id).await?;
                        if record.manifest.executor != requester
                            || record.execution_id != Some(execution_id)
                            || record.phase != DelegationPhase::Running
                        {
                            return Err(ProjectError::PeerIdentityMismatch);
                        }
                        let service = tickets
                            .get()
                            .ok_or(ProjectError::TicketServiceUnavailable)?;
                        let output = service
                            .authorize_remote_build(AuthorizeRemoteBuildInput {
                                delegation_id,
                                execution_id,
                                build_id,
                                build_name,
                                session_id: session_id.ok_or(ProjectError::PeerIdentityMismatch)?,
                                answers,
                                target,
                            })
                            .await?;
                        Ok(ProjectResponse::BuildRunAuthorized {
                            build_id: Some(output.build_id),
                            build_name: output.build_name,
                            steps: output.steps,
                            admission: output.admission,
                            existing_run_id: output.existing_run_id,
                        })
                    }
                    _ => unreachable!(),
                }
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }
}

fn build_authorization_error(error: DelegationClientError) -> ProjectError {
    if let DelegationClientError::Domain(RemoteOperationError::Domain(details)) = &error {
        match details.get("code").and_then(serde_json::Value::as_str) {
            Some("build_name_ambiguous") => {
                if let Some(matches) = details.get("matches")
                    && let Ok(matches) = serde_json::from_value::<Vec<BuildNameMatch>>(matches.clone())
                    && matches.len() > 1
                {
                    return TicketError::BuildNameAmbiguous(matches).into();
                }
            }
            Some("build_selector_invalid") => return TicketError::BuildSelectorInvalid.into(),
            Some("build_run_unresolved") => return TicketError::BuildRunUnresolved.into(),
            _ => {}
        }
    }
    ProjectError::RemoteBuildTransport(Box::new(error))
}
