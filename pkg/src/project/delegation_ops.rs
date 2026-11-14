use std::path::Path;

use aves::flow::FlowId;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use tokio::task::JoinSet;
use uuid::Uuid;

use super::actor::{Actor, AttachCompletion};
use super::messages::{ProjectRequest, ProjectRequestPayload, ProjectResponse};
use super::types::{HandedOverProjectRoot, ProjectError};
use super::workspace::HandedOverProjectRoot as WorkspaceHandedOverProjectRoot;

impl Actor {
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
                    super::tasks::adopt_project_task(
                        &config_dir,
                        &context,
                        &project_id,
                        super::tasks::Adoption {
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
                Some(peer) => super::task_handoff::handoff(&config_dir, &context, &peer, &project_id, task_id, target)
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

    pub(super) fn spawn_delegated_stage_control(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let peer = self.delegation_peer.clone();
        let config_dir = self.config_dir.clone();
        reads.spawn(async move {
            let result = async {
                let (delegation_id, executor) = match &request.payload {
                    ProjectRequestPayload::LandDelegatedStage {
                        delegation_id,
                        executor,
                        ..
                    }
                    | ProjectRequestPayload::InterruptDelegatedStage {
                        delegation_id,
                        executor,
                    } => (*delegation_id, executor.clone()),
                    _ => unreachable!(),
                };
                let peer = peer.as_ref().ok_or(ProjectError::RemoteUnavailable)?;
                let record = super::delegation::read(&config_dir, delegation_id)
                    .await
                    .map_err(|_| ProjectError::TaskDataInvalid)?
                    .ok_or(ProjectError::NotFound)?;
                if record.manifest.executor != executor {
                    return Err(ProjectError::PeerIdentityMismatch);
                }
                let controller = record.manifest.controller;
                let output = match request.payload {
                    ProjectRequestPayload::LandDelegatedStage { decision, .. } => {
                        peer.land_delegation(
                            executor,
                            super::messages::LandDelegationInput {
                                controller,
                                delegation_id,
                                decision,
                            },
                        )
                        .await
                    }
                    ProjectRequestPayload::InterruptDelegatedStage { .. } => {
                        peer.interrupt_delegation(
                            executor,
                            super::messages::InterruptDelegationInput {
                                controller,
                                delegation_id,
                            },
                        )
                        .await
                    }
                    _ => unreachable!(),
                }
                .map_err(|_| ProjectError::RemoteUnavailable)?;
                Ok(ProjectResponse::DelegationUpdated { record: output.record })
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
        reads.spawn(async move {
            let result = async {
                binding?;
                let record = match request.payload {
                    ProjectRequestPayload::DelegateFlow {
                        controller,
                        delegation_id,
                        manifest,
                        transfer_id,
                        descriptor,
                    } => {
                        super::delegation::control::delegate(
                            &config_dir,
                            &context,
                            &controller,
                            delegation_id,
                            manifest,
                            transfer_id,
                            descriptor,
                        )
                        .await?
                    }
                    ProjectRequestPayload::ReadDelegation {
                        controller,
                        delegation_id,
                    } => super::delegation::control::read(&config_dir, &controller, delegation_id).await?,
                    ProjectRequestPayload::AcknowledgeDelegationResult {
                        controller,
                        delegation_id,
                    } => {
                        super::delegation::control::acknowledge_result(&config_dir, &controller, delegation_id).await?
                    }
                    ProjectRequestPayload::InterruptDelegation {
                        controller,
                        delegation_id,
                    } => {
                        super::delegation::control::interrupt(&config_dir, &context, &controller, delegation_id).await?
                    }
                    ProjectRequestPayload::LandDelegation {
                        controller,
                        delegation_id,
                        decision,
                    } => {
                        super::delegation::control::land(
                            &config_dir,
                            &context,
                            landing,
                            &controller,
                            delegation_id,
                            decision,
                        )
                        .await?
                    }
                    _ => unreachable!(),
                };
                Ok(ProjectResponse::DelegationUpdated { record })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(super) async fn spawn_launch_delegated_stage(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let ProjectRequestPayload::LaunchDelegatedStage { project_id, .. } = &request.payload else {
            unreachable!()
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
                let ProjectRequestPayload::LaunchDelegatedStage {
                    project_id,
                    ticket_id: _,
                    stage: _,
                    executor,
                    flow_id,
                    definition,
                    base_commit,
                    delegation_id,
                    interactive_launch,
                    interactive_subject,
                } = request.payload
                else {
                    unreachable!()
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
                let transfer_id = old
                    .as_ref()
                    .and_then(|record| record.manifest.transfer_grants.first())
                    .map(|grant| grant.transfer_id)
                    .unwrap_or_else(Uuid::new_v4);
                let manifest = super::delegation::DelegationManifest {
                    project_id,
                    controller: controller.clone(),
                    executor: executor.clone(),
                    flow_id,
                    base_commit: base_commit.clone(),
                    definition,
                    interactive_launch,
                    interactive_subject,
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
