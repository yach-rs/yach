use std::path::Path;

use crate::ticket::CapabilitySubject;
use crate::user::WorkshopRoom;
use crate::workshop::{
    GetLinkedContextTeamInput, ListWorkshopWorkInput, RoomPayload, dispatch_get_linked_context_team,
    dispatch_list_workshop_work,
};
use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::FlowId;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use tokio::task::JoinSet;
use uuid::Uuid;

use super::actor::{Actor, AttachCompletion, land_execution};
use super::messages::{DelegatedDisposition, LandingOutcome, ProjectRequest, ProjectRequestPayload, ProjectResponse};
use super::types::{HandedOverProjectRoot, ProjectError, StageReviewWorkspace};
use super::workspace::{HandedOverProjectRoot as WorkspaceHandedOverProjectRoot, RootStore, WorkspaceError};

impl Actor {
    /// Resolves the frozen grant before loading the project's local binding or accessing its repository.
    pub(super) async fn fetch_repository_pack(
        &self,
        delegation_id: Uuid,
        transfer_id: Uuid,
        requester: MachineIssuerId,
        wants: Vec<String>,
        haves: Vec<String>,
    ) -> Result<ProjectResponse, ProjectError> {
        let grant = super::delegation::read_pack_grant(&self.config_dir, delegation_id, transfer_id, &requester)
            .await
            .map_err(|error| match error {
                super::delegation::DelegationError::Project(source) => source,
                _ => ProjectError::TaskDataInvalid,
            })?;
        if grant.recipient != requester
            || wants.is_empty()
            || wants
                .iter()
                .any(|want| !grant.authorized_wants.contains(want))
        {
            return Err(ProjectError::TaskDataInvalid);
        }
        let record = super::delegation::read(&self.config_dir, delegation_id)
            .await
            .map_err(|_| ProjectError::TaskDataInvalid)?
            .ok_or(ProjectError::NotFound)?;
        if record
            .result
            .as_ref()
            .is_some_and(|result| result.transfer_id == transfer_id)
        {
            if wants != grant.authorized_wants || requester != record.manifest.controller || !haves.is_empty() {
                return Err(ProjectError::TaskDataInvalid);
            }
            let pack = super::transfer::publish_pack(
                &self.config_dir,
                &self.context,
                super::transfer::PackSource::TransferStore,
                super::transfer::PackIdentity {
                    delegation_id,
                    transfer_id,
                    recipient: grant.recipient,
                    wants,
                    haves,
                },
            )
            .await
            .map_err(|error| ProjectError::Transfer(Box::new(error)))?;
            return Ok(ProjectResponse::RepositoryPackPublished { pack });
        }
        let project = self
            .load_project(&grant.project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let path = project.local_root()?.to_owned();
        let root = tokio::task::spawn_blocking(move || HandedOverProjectRoot::validate(&path).map(|(root, _)| root))
            .await
            .map_err(|error| ProjectError::Transfer(Box::new(super::transfer::TransferError::Worker(error))))??;
        let pack = super::transfer::publish_pack(
            &self.config_dir,
            &self.context,
            super::transfer::PackSource::HandedOver(&root),
            super::transfer::PackIdentity {
                delegation_id,
                transfer_id,
                recipient: grant.recipient,
                wants,
                haves,
            },
        )
        .await
        .map_err(|error| ProjectError::Transfer(Box::new(error)))?;
        Ok(ProjectResponse::RepositoryPackPublished { pack })
    }

    pub(super) async fn spawn_adopt_project_task(
        &self,
        request: ProjectRequest,
        attaches: &mut JoinSet<AttachCompletion>,
    ) {
        let ProjectRequestPayload::AdoptProjectTask { project_id, .. } = &request.payload else {
            unreachable!()
        };
        let project_id = project_id.clone();
        let config_dir = self.config_dir.clone();
        let context = self.context.clone();
        let root = match self.load_project(&project_id).await {
            Ok(Some(project)) => project
                .local_root()
                .and_then(|path| WorkspaceHandedOverProjectRoot::new(path).map_err(Into::into)),
            Ok(None) => Err(ProjectError::NotFound),
            Err(error) => Err(error),
        };
        attaches.spawn(async move {
            let ProjectRequestPayload::AdoptProjectTask {
                controller: _,
                project_id: _,
                task_id,
                definition,
                schedule,
                next_fire_at,
                last_fired_at,
                fence_generation,
            } = request.payload
            else {
                unreachable!()
            };
            let result = match root {
                Ok(root) => {
                    super::routines::adopt_project_task(
                        &config_dir,
                        &context,
                        &project_id,
                        super::routines::Adoption {
                            task_id,
                            definition,
                            schedule,
                            next_fire_at,
                            last_fired_at,
                            fence_generation,
                            root,
                        },
                    )
                    .await
                }
                Err(error) => Err(error),
            };
            (request.reply_to, project_id, result)
        });
    }

    pub(super) fn spawn_hand_off_project_task(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let ProjectRequestPayload::HandOffProjectTask {
            project_id,
            task_id,
            target,
        } = &request.payload
        else {
            unreachable!()
        };
        let (project_id, task_id, target) = (project_id.clone(), *task_id, target.clone());
        let config_dir = self.config_dir.clone();
        let context = self.context.clone();
        let peer = self.delegation_peer.clone();
        reads.spawn(async move {
            let result = match peer {
                Some(peer) => super::routine_handoff::handoff(&config_dir, &context, &peer, &project_id, task_id, target)
                    .await
                    .map(|()| ProjectResponse::ProjectTaskHandedOff),
                None => Err(ProjectError::RemoteUnavailable),
            };
            let _ = request.reply_to.send(result);
        });
    }

    pub(super) fn spawn_read_delegation_review(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let ProjectRequestPayload::ReadDelegationReview { delegation_id } = &request.payload else {
            unreachable!()
        };
        let id = *delegation_id;
        let config_dir = self.config_dir.clone();
        let peer = self.delegation_peer.clone();
        reads.spawn(async move {
            let result = async {
                let record = super::delegation::read(&config_dir, id)
                    .await
                    .map_err(|_| ProjectError::TaskDataInvalid)?
                    .ok_or(ProjectError::NotFound)?;
                if let Some(peer) = peer.as_ref() {
                    let _ = super::delegation::results::review_snapshot(
                        peer,
                        record.manifest.executor,
                        record.manifest.controller,
                        id,
                    )
                    .await;
                }
                Ok(ProjectResponse::DelegationReviewRead { available: false })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(super) fn spawn_read_delegation_for_flow(
        &self,
        flow_id: FlowId,
        request: ProjectRequest,
        reads: &mut JoinSet<()>,
    ) {
        let config_dir = self.config_dir.clone();
        let context = self.context.clone();
        reads.spawn(async move {
            let result = async {
                let id = super::delegation::read_by_flow(&config_dir, flow_id)
                    .await
                    .map_err(|_| ProjectError::TaskDataInvalid)?;
                let record = match id {
                    Some(id) => {
                        let record = super::delegation::read(&config_dir, id)
                            .await
                            .map_err(|_| ProjectError::TaskDataInvalid)?
                            .ok_or(ProjectError::NotFound)?;
                        let local = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
                            .await
                            .map_err(|_| ProjectError::RemoteUnavailable)?
                            .status
                            .transport_identity;
                        if record.manifest.executor == local {
                            Some(record)
                        } else {
                            None
                        }
                    }
                    None => None,
                };
                let delegation_id = record.as_ref().and(id);
                Ok(ProjectResponse::DelegationForFlowRead { record, delegation_id })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(super) fn spawn_delegated_trial_control(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let peer = self.delegation_peer.clone();
        let config_dir = self.config_dir.clone();
        reads.spawn(async move {
            let result = async {
                let (delegation_id, executor, acknowledge) = match request.payload {
                    ProjectRequestPayload::ReadDelegatedTrial {
                        delegation_id,
                        executor,
                    } => (delegation_id, executor, false),
                    ProjectRequestPayload::AcknowledgeDelegatedTrial {
                        delegation_id,
                        executor,
                    } => (delegation_id, executor, true),
                    _ => unreachable!(),
                };
                let local = super::delegation::read(&config_dir, delegation_id)
                    .await
                    .map_err(|_| ProjectError::TaskDataInvalid)?
                    .ok_or(ProjectError::NotFound)?;
                if local.manifest.executor != executor
                    || !matches!(
                        local.manifest.purpose,
                        super::delegation::DelegationPurpose::WorkshopTrial { .. }
                    )
                {
                    return Err(ProjectError::PeerIdentityMismatch);
                }
                let peer = peer.as_ref().ok_or(ProjectError::RemoteUnavailable)?;
                let output = if acknowledge {
                    peer.acknowledge_result(
                        executor,
                        super::messages::AcknowledgeDelegationResultInput {
                            controller: local.manifest.controller.clone(),
                            delegation_id,
                        },
                    )
                    .await
                } else {
                    peer.read_delegation(
                        executor,
                        super::messages::ReadDelegationInput {
                            controller: local.manifest.controller.clone(),
                            delegation_id,
                        },
                    )
                    .await
                }
                .map_err(|_| ProjectError::RemoteUnavailable)?;
                if output.record.manifest != local.manifest
                    || local.execution_id.is_some() && output.record.execution_id != local.execution_id
                {
                    return Err(ProjectError::TaskDataInvalid);
                }
                Ok(ProjectResponse::DelegationUpdated { record: output.record })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(super) fn spawn_delegated_stage_control(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let peer = self.delegation_peer.clone();
        let config_dir = self.config_dir.clone();
        let landing = self.landing.clone();
        let stage_review_lock = self.stage_review_lock.clone();
        let hook = self.workspace_hook.clone();
        reads.spawn(async move {
            let result = async {
                let (delegation_id, executor, disposition) = match &request.payload {
                    ProjectRequestPayload::LandDelegatedStage {
                        delegation_id,
                        executor,
                        disposition,
                        ..
                    } => (*delegation_id, executor.clone(), disposition.clone()),
                    ProjectRequestPayload::InterruptDelegatedStage {
                        delegation_id,
                        executor,
                    } => (*delegation_id, executor.clone(), None),
                    _ => unreachable!(),
                };
                let record = super::delegation::read(&config_dir, delegation_id)
                    .await
                    .map_err(|_| ProjectError::TaskDataInvalid)?
                    .ok_or(ProjectError::NotFound)?;
                if record.manifest.executor != executor {
                    return Err(ProjectError::PeerIdentityMismatch);
                }
                if matches!(
                    &request.payload,
                    ProjectRequestPayload::LandDelegatedStage {
                        decision: LandingOutcome::Accepted,
                        ..
                    }
                ) {
                    let execution = record
                        .execution_id
                        .ok_or(ProjectError::StartOutcomeUnknown)?;
                    let guard = stage_review_lock.lock().await;
                    let materialized = super::delegation::find_by_execution(&config_dir, execution)
                        .await
                        .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?
                        .ok_or(ProjectError::StartOutcomeUnknown)?;
                    if materialized.id != delegation_id {
                        return Err(ProjectError::TaskDataInvalid);
                    }
                    let root_id = if materialized.local_materialization_phase == "ready" {
                        materialized
                            .local_ready_root_id
                            .ok_or(WorkspaceError::RootRecordNotFound)?
                    } else {
                        match super::stage_review::prepare_returned(
                            &config_dir,
                            record.manifest.project_id.clone(),
                            record.manifest.flow_id,
                            execution,
                            materialized,
                            hook.as_deref(),
                        )
                        .await?
                        {
                            StageReviewWorkspace::Ready { root_id, .. } => root_id,
                            StageReviewWorkspace::Pending { .. } => {
                                return Err(WorkspaceError::LandingIncomplete.into());
                            }
                        }
                    };
                    let root = RootStore::new(&config_dir).load(&root_id).await?;
                    if root.root_id != root_id
                        || root.flow_id != record.manifest.flow_id
                        || root.execution_id != execution
                    {
                        return Err(WorkspaceError::JobRecordExecutionMismatch.into());
                    }
                    drop(guard);
                    land_execution(landing, execution, LandingOutcome::Accepted).await?;
                    let frozen_disposition = hook
                        .as_deref()
                        .ok_or(ProjectError::RemoteUnavailable)?
                        .frozen_delegated_disposition(record.manifest.flow_id, execution, LandingOutcome::Accepted)
                        .await?;
                    if disposition
                        .as_ref()
                        .is_some_and(|provided| provided != &frozen_disposition)
                    {
                        return Err(WorkspaceError::DelegatedDispositionConflict.into());
                    }
                    let output = super::delegation::results::forward_landed_disposition(
                        super::delegation::results::LandedDispositionWork {
                            peer: peer.as_ref(),
                            executor,
                            controller: record.manifest.controller.clone(),
                            delegation_id,
                            execution_id: execution,
                            decision: LandingOutcome::Accepted,
                            disposition: frozen_disposition,
                            hook: hook.as_deref(),
                        },
                    )
                    .await?;
                    return Ok(ProjectResponse::DelegatedStageLanded {
                        record: output.record,
                        signed_effect: output.signed_effect,
                    });
                }
                let controller = record.manifest.controller.clone();
                let response = match request.payload {
                    ProjectRequestPayload::LandDelegatedStage { decision, .. } => {
                        let execution = record
                            .execution_id
                            .ok_or(ProjectError::StartOutcomeUnknown)?;
                        land_execution(landing, execution, decision).await?;
                        let frozen_disposition = hook
                            .as_deref()
                            .ok_or(ProjectError::RemoteUnavailable)?
                            .frozen_delegated_disposition(record.manifest.flow_id, execution, decision)
                            .await?;
                        if disposition
                            .as_ref()
                            .is_some_and(|provided| provided != &frozen_disposition)
                        {
                            return Err(WorkspaceError::DelegatedDispositionConflict.into());
                        }
                        let output = super::delegation::results::forward_landed_disposition(
                            super::delegation::results::LandedDispositionWork {
                                peer: peer.as_ref(),
                                executor,
                                controller,
                                delegation_id,
                                execution_id: execution,
                                decision,
                                disposition: frozen_disposition,
                                hook: hook.as_deref(),
                            },
                        )
                        .await?;
                        ProjectResponse::DelegatedStageLanded {
                            record: output.record,
                            signed_effect: output.signed_effect,
                        }
                    }
                    ProjectRequestPayload::InterruptDelegatedStage { .. } => {
                        let peer = peer.as_ref().ok_or(ProjectError::RemoteUnavailable)?;
                        let output = peer
                            .interrupt_delegation(
                                executor,
                                super::messages::InterruptDelegationInput {
                                    controller,
                                    delegation_id,
                                },
                            )
                            .await
                            .map_err(|_| ProjectError::RemoteUnavailable)?;
                        ProjectResponse::DelegationUpdated { record: output.record }
                    }
                    _ => unreachable!(),
                };
                Ok(response)
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(super) async fn spawn_delegation_control(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let binding = if let ProjectRequestPayload::DelegateFlow { manifest, .. } = &request.payload {
            match self.load_project(&manifest.project_id).await {
                Ok(Some(project)) => project.local_root().map(|_| ()),
                Ok(None) => Err(ProjectError::NotFound),
                Err(error) => Err(error),
            }
        } else {
            Ok(())
        };
        let config_dir = self.config_dir.clone();
        let context = self.context.clone();
        let landing = self.landing.clone();
        let hook = self.workspace_hook.clone();
        reads.spawn(async move {
            let result = async {
                binding?;
                let response = match request.payload {
                    ProjectRequestPayload::DelegateFlow {
                        controller,
                        delegation_id,
                        manifest,
                        transfer_id,
                        descriptor,
                    } => ProjectResponse::DelegationUpdated {
                        record: super::delegation::control::delegate(
                            &config_dir,
                            &context,
                            &controller,
                            delegation_id,
                            manifest,
                            transfer_id,
                            descriptor,
                        )
                        .await?,
                    },
                    ProjectRequestPayload::ReadDelegation {
                        controller,
                        delegation_id,
                    } => ProjectResponse::DelegationUpdated {
                        record: super::delegation::control::read(&config_dir, &controller, delegation_id).await?,
                    },
                    ProjectRequestPayload::AcknowledgeDelegationResult {
                        controller,
                        delegation_id,
                    } => ProjectResponse::DelegationUpdated {
                        record: super::delegation::control::acknowledge_result(
                            &config_dir,
                            &controller,
                            delegation_id,
                            landing,
                        )
                        .await?,
                    },
                    ProjectRequestPayload::InterruptDelegation {
                        controller,
                        delegation_id,
                    } => ProjectResponse::DelegationUpdated {
                        record: super::delegation::control::interrupt(
                            &config_dir,
                            &context,
                            &controller,
                            delegation_id,
                        )
                        .await?,
                    },
                    ProjectRequestPayload::LandDelegation {
                        controller,
                        delegation_id,
                        decision,
                        disposition,
                    } => {
                        let disposition_matches_decision = matches!(
                            (&disposition, decision),
                            (DelegatedDisposition::Accepted { .. }, LandingOutcome::Accepted)
                                | (DelegatedDisposition::Cancelled { .. }, LandingOutcome::Discarded)
                        );
                        if !disposition_matches_decision {
                            return Err(ProjectError::TaskDataInvalid);
                        }
                        let mut record = super::delegation::read(&config_dir, delegation_id)
                            .await
                            .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?
                            .ok_or(ProjectError::NotFound)?;
                        let execution = record
                            .execution_id
                            .ok_or(ProjectError::StartOutcomeUnknown)?;
                        if record.manifest.controller != controller {
                            return Err(ProjectError::PeerIdentityMismatch);
                        }
                        if record.phase == super::delegation::DelegationPhase::Finished {
                            record = super::delegation::advance(
                                &config_dir,
                                delegation_id,
                                super::delegation::DelegationPhase::Finished,
                                super::delegation::DelegationPhase::Landed,
                                Some(execution),
                            )
                            .await
                            .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?;
                        } else if record.phase != super::delegation::DelegationPhase::Landed {
                            return Err(ProjectError::TaskDataInvalid);
                        }
                        let terminal = record
                            .result
                            .as_ref()
                            .and_then(|result| result.terminal.as_ref())
                            .ok_or(ProjectError::TaskDataInvalid)?;
                        let terminal_matches_disposition = match &disposition {
                            DelegatedDisposition::Accepted { .. } => {
                                terminal.status == aves::flow::FlowExecutionStatus::Succeeded
                            }
                            DelegatedDisposition::Cancelled { .. } => matches!(
                                terminal.status,
                                aves::flow::FlowExecutionStatus::Succeeded
                                    | aves::flow::FlowExecutionStatus::Failed
                                    | aves::flow::FlowExecutionStatus::Aborted
                            ),
                        };
                        if terminal.flow_id != record.manifest.flow_id
                            || terminal.execution_id != execution
                            || !terminal_matches_disposition
                        {
                            return Err(ProjectError::TaskDataInvalid);
                        }
                        let machine_record =
                            super::delegation::results::delegated_machine_record(execution, disposition)?;
                        let signed_effect = hook
                            .as_deref()
                            .ok_or(ProjectError::RemoteUnavailable)?
                            .sign_executor_disposition(execution, machine_record)
                            .await?;
                        ProjectResponse::DelegatedStageLanded { record, signed_effect }
                    }
                    _ => unreachable!(),
                };
                Ok(response)
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(super) async fn spawn_launch_delegated_stage(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let project_id = match &request.payload {
            ProjectRequestPayload::LaunchDelegatedStage { project_id, .. }
            | ProjectRequestPayload::LaunchDelegatedTrial { project_id, .. } => project_id,
            _ => unreachable!(),
        };
        let root = match self.load_project(project_id).await {
            Ok(Some(project)) => project.local_root().map(Path::to_path_buf),
            Ok(None) => Err(ProjectError::NotFound),
            Err(error) => Err(error),
        };
        let config_dir = self.config_dir.clone();
        let context = self.context.clone();
        let peer = self.delegation_peer.clone();
        reads.spawn(async move {
            let result = async {
                let (
                    project_id,
                    executor,
                    flow_id,
                    definition,
                    base_commit,
                    delegation_id,
                    interactive_launch,
                    interactive_subject,
                    session_name,
                    purpose,
                ) = match request.payload {
                    ProjectRequestPayload::LaunchDelegatedStage {
                        project_id,
                        executor,
                        flow_id,
                        definition,
                        base_commit,
                        delegation_id,
                        interactive_launch,
                        interactive_subject,
                        session_name,
                        ..
                    } => (
                        project_id,
                        executor,
                        flow_id,
                        definition,
                        base_commit,
                        delegation_id,
                        interactive_launch,
                        interactive_subject,
                        session_name,
                        super::delegation::DelegationPurpose::Stage,
                    ),
                    ProjectRequestPayload::LaunchDelegatedTrial {
                        project_id,
                        trial_id,
                        executor,
                        flow_id,
                        definition,
                        base_commit,
                        delegation_id,
                    } => (
                        project_id,
                        executor,
                        flow_id,
                        definition,
                        base_commit,
                        delegation_id,
                        None,
                        None,
                        None,
                        super::delegation::DelegationPurpose::WorkshopTrial { trial_id },
                    ),
                    _ => unreachable!(),
                };
                let path = root?;
                let root =
                    tokio::task::spawn_blocking(move || HandedOverProjectRoot::validate(&path).map(|(root, _)| root))
                        .await
                        .map_err(|error| {
                            ProjectError::Transfer(Box::new(super::transfer::TransferError::Worker(error)))
                        })??;
                let controller = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
                    .await
                    .map_err(|_| ProjectError::RemoteUnavailable)?
                    .status
                    .transport_identity;
                let old = super::delegation::read(&config_dir, delegation_id)
                    .await
                    .map_err(|_| ProjectError::TaskDataInvalid)?;
                let delegated_context = if let Some(record) = &old {
                    record.manifest.context.clone()
                } else {
                    capture_delegated_context(&context, &project_id, interactive_subject.as_ref()).await?
                };
                let transfer_id = old
                    .as_ref()
                    .and_then(|record| record.manifest.transfer_grants.first())
                    .map(|grant| grant.transfer_id)
                    .unwrap_or_else(Uuid::new_v4);
                let manifest = super::delegation::DelegationManifest {
                    purpose,
                    project_id,
                    controller: controller.clone(),
                    executor: executor.clone(),
                    flow_id,
                    base_commit: base_commit.clone(),
                    definition,
                    interactive_launch,
                    interactive_subject,
                    context: delegated_context,
                    session_name,
                    transfer_grants: vec![super::delegation::TransferGrant {
                        transfer_id,
                        requester: executor.clone(),
                        authorized_wants: vec![base_commit.clone()],
                    }],
                };
                let local = super::delegation::create(&config_dir, delegation_id, &manifest)
                    .await
                    .map_err(|_| ProjectError::TaskDataInvalid)?;
                let peer = peer.as_ref().ok_or(ProjectError::RemoteUnavailable)?;
                let descriptor = super::transfer::publish_pack(
                    &config_dir,
                    &context,
                    super::transfer::PackSource::HandedOver(&root),
                    super::transfer::PackIdentity {
                        delegation_id,
                        transfer_id,
                        recipient: executor.clone(),
                        wants: vec![base_commit],
                        haves: Vec::new(),
                    },
                )
                .await
                .map_err(|error| ProjectError::Transfer(Box::new(error)))?;
                let remote = peer
                    .delegate_flow(
                        executor,
                        super::messages::DelegateFlowInput {
                            controller,
                            delegation_id,
                            manifest: manifest.clone(),
                            transfer_id,
                            descriptor,
                        },
                    )
                    .await
                    .map_err(|_| ProjectError::RemoteUnavailable)?
                    .record;
                if remote.manifest != manifest {
                    return Err(ProjectError::TaskDataInvalid);
                }
                if let Some(execution) = remote.execution_id {
                    if local.phase == super::delegation::DelegationPhase::Prepared {
                        super::delegation::advance(
                            &config_dir,
                            delegation_id,
                            local.phase,
                            super::delegation::DelegationPhase::StartAttempted,
                            None,
                        )
                        .await
                        .map_err(|_| ProjectError::TaskDataInvalid)?;
                    }
                    super::delegation::adopt_terminal(&config_dir, delegation_id, flow_id, execution)
                        .await
                        .map_err(|_| ProjectError::TaskDataInvalid)?;
                }
                Ok(ProjectResponse::DelegationUpdated { record: remote })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }
}

async fn capture_delegated_context(
    context: &BusRpcContext,
    project: &str,
    subject: Option<&CapabilitySubject>,
) -> Result<Option<super::delegation::DelegatedContext>, ProjectError> {
    let Some(CapabilitySubject::Team(leader)) = subject else {
        return Ok(None);
    };
    let team = dispatch_get_linked_context_team(
        context,
        GetLinkedContextTeamInput {
            project_id: project.to_owned(),
            base_leader_id: leader.clone(),
        },
    )
    .await
    .map_err(|_| ProjectError::TaskDataInvalid)?
    .team;
    let Some(team) = team else { return Ok(None) };
    let items = dispatch_list_workshop_work(
        context,
        ListWorkshopWorkInput {
            room: Some(WorkshopRoom::Context),
        },
    )
    .await
    .map_err(|_| ProjectError::TaskDataInvalid)?
    .items;
    let mut skills = Vec::with_capacity(team.skills.len());
    for skill in team.skills {
        let revision = items
            .iter()
            .find(|item| item.id == skill.work_item_id)
            .and_then(|item| {
                item.revisions
                    .iter()
                    .find(|revision| revision.revision == skill.revision)
            })
            .ok_or(ProjectError::TaskDataInvalid)?;
        let RoomPayload::Context(payload) = revision.payload.clone() else {
            return Err(ProjectError::TaskDataInvalid);
        };
        skills.push(super::delegation::DelegatedContextSkill {
            work_item_id: skill.work_item_id,
            revision: skill.revision,
            skill_id: skill.skill_id,
            payload,
        });
    }
    Ok(Some(super::delegation::DelegatedContext {
        leader_base: leader.clone(),
        skills,
    }))
}
