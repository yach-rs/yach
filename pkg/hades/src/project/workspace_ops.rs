use aves::flow::{FlowExecutionId, FlowId};
use aves::utils::database::connect_database;
use jj_lib::object_id::ObjectId as _;

use crate::utils::database::open_local_db;

use super::actor::Actor;
use super::messages::ProjectResponse;
use super::messages::{
    CleanupMergeBackInput, PrepareMergeBackWorktreeInput, ProjectRequestPayload, VerifyMergeBackResultInput,
    WriteMergeBackResultInput,
};
use super::types::{ProjectCommitBack, ProjectError, ProjectLandingState, ProjectWorkspaceIntent};
use super::workspace::merge_back;
use super::workspace::{
    HandedOverProjectRoot as WorkspaceHandedOverProjectRoot, JobRecordStore, SET_WORKSPACE_INTENT_CANCEL_MODE_SQL,
    WorkspaceCancelMode, WorkspaceError, WorkspaceIntent, WorkspaceIntentSource, approve_setup_command,
    checked_out_branch, commit_back, list_setup,
};

/// Executes a merge-back operation outside the Project mailbox.
pub(super) async fn run_merge_back(
    root: std::path::PathBuf,
    direct_parent: Option<std::path::PathBuf>,
    payload: ProjectRequestPayload,
) -> Result<ProjectResponse, ProjectError> {
    let primary_prepare = matches!(
        &payload,
        ProjectRequestPayload::PrepareMergeBackWorktree { location: None, .. }
    );
    let checked_out = if primary_prepare || matches!(&payload, ProjectRequestPayload::PrepareDirectMergeLocation { .. })
    {
        checked_out_branch(root.clone()).await?
    } else {
        None
    };
    let clean = if primary_prepare {
        matches!(
            super::workspace::read_dirty_count(root.clone()).await?,
            super::workspace::ProjectDirtyCount::Available { files: 0 }
        )
    } else {
        false
    };
    tokio::task::spawn_blocking(move || {
        let root = std::fs::canonicalize(&root).map_err(|source| WorkspaceError::WorkspaceIo {
            path: root.clone(),
            source,
        })?;
        match payload {
            ProjectRequestPayload::PrepareDirectMergeLocation {
                worktree_id,
                ticket_id,
                stage_number,
                destination,
                destination_override,
                recorded_takeoff_branch,
                ..
            } => {
                let parent = direct_parent
                    .as_deref()
                    .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
                let (destination, destination_tip, phase_ref_oid) = merge_back::resolve_direct_inputs(
                    &root,
                    &ticket_id,
                    stage_number,
                    &destination,
                    destination_override.as_deref(),
                    recorded_takeoff_branch.as_deref(),
                    checked_out.as_deref(),
                )?;
                let existed = parent.join(worktree_id.to_string()).exists();
                let location = if existed {
                    merge_back::reuse_merge_location(&root, parent, worktree_id, &destination)?
                } else {
                    merge_back::resolve_merge_location(&root, parent, worktree_id, &destination)?
                };
                let created = !existed && location.managed_parent != root;
                let verified = merge_back::resolve_direct_inputs(
                    &root,
                    &ticket_id,
                    stage_number,
                    &destination,
                    destination_override.as_deref(),
                    recorded_takeoff_branch.as_deref(),
                    checked_out.as_deref(),
                )
                .and_then(|(_, tip, phase)| {
                    if tip != destination_tip || phase != phase_ref_oid {
                        return Err(WorkspaceError::FallbackRefMoved.into());
                    }
                    Ok(())
                });
                if let Err(error) = verified {
                    if created && let Err(cleanup_error) = merge_back::rollback_unpinned_creation(&root, &location) {
                        tracing::warn!(%cleanup_error, "Unable to roll back unpinned merge location");
                    }
                    return Err(error);
                }
                Ok(ProjectResponse::DirectMergeLocationPrepared {
                    destination,
                    destination_tip,
                    phase_ref_oid,
                    created,
                    location: super::messages::DirectMergeLocation {
                        worktree_id: location.worktree_id,
                        managed_parent: location.managed_parent,
                        worktree_path: location.worktree_path,
                    },
                })
            }
            ProjectRequestPayload::ApplyDirectMerge {
                location,
                destination,
                phase,
                destination_tip: pinned_destination_tip,
                phase_tip: pinned_phase_tip,
                message,
                ..
            } => {
                let parent = direct_parent
                    .as_deref()
                    .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
                let result = (|| -> Result<_, ProjectError> {
                    if location.managed_parent == root && location.worktree_path != root {
                        return Err(WorkspaceError::JobRecordPathInvalid.into());
                    } else if location.managed_parent != root {
                        if location.managed_parent != parent {
                            return Err(WorkspaceError::JobRecordPathInvalid.into());
                        }
                        let checked =
                            merge_back::reuse_merge_location(&root, parent, location.worktree_id, &destination)?;
                        if checked.worktree_path != location.worktree_path {
                            return Err(WorkspaceError::JobRecordPathInvalid.into());
                        }
                    }
                    let repo = gix::open::Options::isolated()
                        .open(&location.worktree_path)
                        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
                        .to_thread_local();
                    let tip = |branch: &str| -> Result<String, ProjectError> {
                        let name = ["refs/heads/", branch].concat();
                        Ok(repo
                            .try_find_reference(name.as_str())
                            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
                            .and_then(|reference| reference.try_id().map(|id| id.detach().to_string()))
                            .ok_or(WorkspaceError::FallbackRefMoved)?)
                    };
                    let destination_tip = tip(&destination)?;
                    let phase_tip = tip(&phase)?;
                    if destination_tip != pinned_destination_tip || phase_tip != pinned_phase_tip {
                        return Err(WorkspaceError::FallbackRefMoved.into());
                    }
                    let applied = merge_back::compute_and_apply_direct_merge(
                        &location.worktree_path,
                        &location.worktree_path,
                        &destination,
                        &phase,
                        &pinned_destination_tip,
                        &pinned_phase_tip,
                        message.as_deref(),
                    )?;
                    Ok(match applied {
                        merge_back::DirectMergeApplied::Merged(tip, fast_forward) => {
                            super::messages::DirectMergeResult::Merged {
                                tip: tip.to_string(),
                                shape: if fast_forward {
                                    super::messages::DirectMergeShape::FastForward
                                } else {
                                    super::messages::DirectMergeShape::Merge
                                },
                                location: location.clone(),
                            }
                        }
                        merge_back::DirectMergeApplied::Conflict => {
                            if tip(&destination)? != destination_tip || tip(&phase)? != phase_tip {
                                return Err(WorkspaceError::FallbackRefMoved.into());
                            }
                            super::messages::DirectMergeResult::Conflict {
                                location: location.clone(),
                                destination_tip,
                                phase_tip,
                            }
                        }
                        merge_back::DirectMergeApplied::UpToDate => {
                            let repo = gix::open::Options::isolated()
                                .open(&location.worktree_path)
                                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
                                .to_thread_local();
                            let name = ["refs/heads/", &destination].concat();
                            let tip = repo
                                .try_find_reference(name.as_str())
                                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
                                .and_then(|reference| reference.try_id().map(|id| id.detach()))
                                .ok_or(WorkspaceError::MergeBackDestinationMissing)?;
                            super::messages::DirectMergeResult::UpToDate {
                                tip: tip.to_string(),
                                location: location.clone(),
                            }
                        }
                    })
                })();
                let result = match result {
                    Ok(result) => result,
                    Err(error) => {
                        use super::messages::DirectMergeRefusal;
                        let refusal = match &error {
                            ProjectError::BranchDirty => DirectMergeRefusal::CheckoutDirty,
                            ProjectError::Workspace(workspace) => match workspace.as_ref() {
                                WorkspaceError::DirectMergeUnsafe => DirectMergeRefusal::Unsafe,
                                WorkspaceError::MergeBackDestinationMoved | WorkspaceError::FallbackRefMoved => {
                                    DirectMergeRefusal::RefMoved
                                }
                                WorkspaceError::FallbackStateUnknown => DirectMergeRefusal::StateUnknown,
                                _ => return Err(error),
                            },
                            _ => return Err(error),
                        };
                        tracing::warn!(%error, "Direct merge refused");
                        super::messages::DirectMergeResult::Refused { refusal, location }
                    }
                };
                Ok(ProjectResponse::DirectMergeApplied { result })
            }
            ProjectRequestPayload::RollbackUnpinnedMergeLocation { location, .. } => {
                let parent = direct_parent
                    .as_deref()
                    .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
                if location.managed_parent == root && location.worktree_path == root {
                    return Ok(ProjectResponse::UnpinnedMergeLocationRolledBack);
                }
                if location.managed_parent != parent {
                    return Err(WorkspaceError::JobRecordPathInvalid.into());
                }
                let creation = merge_back::MergeLocation {
                    worktree_id: location.worktree_id,
                    managed_parent: location.managed_parent,
                    worktree_path: location.worktree_path,
                };
                merge_back::rollback_unpinned_creation(&root, &creation)?;
                Ok(ProjectResponse::UnpinnedMergeLocationRolledBack)
            }
            ProjectRequestPayload::CleanupDirectMerge {
                project_id,
                ticket_id,
                stage_number,
                attempt_id,
                worktree_id,
                managed_parent,
                recorded_phase_ref_oid,
            } => {
                let parent = direct_parent
                    .as_deref()
                    .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
                if managed_parent
                    .as_deref()
                    .is_none_or(|value| value != parent && value != root.as_path())
                {
                    return Err(WorkspaceError::JobRecordPathInvalid.into());
                }
                merge_back::cleanup_direct_merge(
                    &root,
                    CleanupMergeBackInput {
                        project_id,
                        ticket_id,
                        stage_number,
                        attempt_id,
                        worktree_id,
                        managed_parent,
                        recorded_phase_ref_oid,
                    },
                )
            }
            ProjectRequestPayload::PrepareMergeBackWorktree {
                project_id,
                ticket_id,
                stage_number,
                attempt_id,
                worktree_id,
                managed_parent,
                destination_override,
                recorded_takeoff_branch,
                location,
                pinned_destination_tip,
                pinned_phase_tip,
            } => {
                let input = PrepareMergeBackWorktreeInput {
                    project_id,
                    ticket_id,
                    stage_number,
                    attempt_id,
                    worktree_id,
                    managed_parent,
                    destination_override,
                    recorded_takeoff_branch,
                    location,
                    pinned_destination_tip,
                    pinned_phase_tip,
                };
                if input.location.is_none() {
                    merge_back::prepare(&root, checked_out, clean, input)
                } else {
                    let parent = direct_parent
                        .as_deref()
                        .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
                    merge_back::prepare_linked_fallback(&root, parent, input)
                }
            }
            ProjectRequestPayload::WriteMergeBackResult {
                project_id,
                ticket_id,
                stage_number,
                attempt_id,
                worktree_id,
                managed_parent,
                commit,
            } => merge_back::write_result(
                &root,
                WriteMergeBackResultInput {
                    project_id,
                    ticket_id,
                    stage_number,
                    attempt_id,
                    worktree_id,
                    managed_parent,
                    commit,
                },
            ),
            ProjectRequestPayload::VerifyMergeBackResult {
                project_id,
                ticket_id,
                stage_number,
                attempt_id,
                worktree_id,
                managed_parent,
                manual_return,
            } => merge_back::verify_result(
                &root,
                VerifyMergeBackResultInput {
                    project_id,
                    ticket_id,
                    stage_number,
                    attempt_id,
                    worktree_id,
                    managed_parent,
                    manual_return,
                },
            ),
            ProjectRequestPayload::CleanupMergeBack {
                project_id,
                ticket_id,
                stage_number,
                attempt_id,
                worktree_id,
                managed_parent,
                recorded_phase_ref_oid,
            } => merge_back::cleanup(
                &root,
                CleanupMergeBackInput {
                    project_id,
                    ticket_id,
                    stage_number,
                    attempt_id,
                    worktree_id,
                    managed_parent,
                    recorded_phase_ref_oid,
                },
            ),
            _ => Err(WorkspaceError::LandingHandoffUnavailable.into()),
        }
    })
    .await
    .map_err(WorkspaceError::JobRecordWorker)?
}

impl Actor {
    pub(super) async fn read_merge_back_eligibility(
        &self,
        ticket_id: crate::ticket::TicketId,
        stage_number: u32,
    ) -> Result<ProjectResponse, ProjectError> {
        let execution_id =
            super::workspace::stage_merge_back_eligibility(&self.config_dir, &ticket_id, stage_number).await?;
        Ok(ProjectResponse::MergeBackEligibilityRead {
            eligible: execution_id.is_some(),
            execution_id,
        })
    }

    /// Lists the project's workspace setup commands and whether each is approved; none while unbound.
    pub(super) async fn list_workspace_setup(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let commands = match project.local_root() {
            Ok(root) => list_setup(&self.config_dir, &project_id, root).await?,
            Err(_) => Vec::new(),
        };
        Ok(ProjectResponse::WorkspaceSetupListed { commands })
    }

    /// Approves one exact setup command for the project.
    pub(super) async fn approve_workspace_setup_command(
        &self,
        project_id: String,
        command: String,
    ) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        approve_setup_command(&self.config_dir, &project_id, &command).await?;
        Ok(ProjectResponse::WorkspaceSetupApproved)
    }

    /// Commits a single landed stage under its ticket-specific ref.
    pub(super) async fn commit_back_stage(
        &self,
        project_id: String,
        ticket_id: String,
        stage_number: u32,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<ProjectResponse, ProjectError> {
        if ticket_id.contains('/') {
            return Err(WorkspaceError::CommitBackRefInvalid.into());
        }
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let state = JobRecordStore::new(&self.config_dir)
            .read_landing(flow_id, execution_id)
            .await?;
        if !matches!(state, ProjectLandingState::Landed { .. }) {
            return Err(WorkspaceError::CommitBackReleased {
                execution_id: execution_id.to_string(),
            }
            .into());
        }
        let requested_ref = ["yach/", &ticket_id, "/", &stage_number.to_string()].concat();
        let result = commit_back(
            &self.config_dir,
            &self.settings,
            project.local_root()?,
            &[execution_id],
            Some(&requested_ref),
        )
        .await?;
        Ok(ProjectResponse::StageCommittedBack {
            result: ProjectCommitBack {
                local_ref: result.local_ref.as_str().to_owned(),
                commit_id: result.final_commit_id.hex(),
                commits: result.commits.iter().map(|commit| commit.hex()).collect(),
                git_baseline: result.git_baseline,
                already_done: result.already_done,
            },
        })
    }

    pub(super) async fn save_workspace_intent(
        &self,
        intent: ProjectWorkspaceIntent,
        if_absent: bool,
    ) -> Result<ProjectResponse, ProjectError> {
        let source = match intent.source {
            WorkspaceIntentSource::Project { root } => WorkspaceIntentSource::Project {
                root: WorkspaceHandedOverProjectRoot::new(root.as_path())?,
            },
            WorkspaceIntentSource::RecordedRoot { reference } => WorkspaceIntentSource::RecordedRoot { reference },
            WorkspaceIntentSource::RecordedLanding { flow_id, execution_id } => {
                WorkspaceIntentSource::RecordedLanding { flow_id, execution_id }
            }
            WorkspaceIntentSource::GitCommit { root, commit_id } => WorkspaceIntentSource::GitCommit {
                root: WorkspaceHandedOverProjectRoot::new(root.as_path())?,
                commit_id,
            },
            WorkspaceIntentSource::TransferCommit { commit_id } => WorkspaceIntentSource::TransferCommit { commit_id },
            WorkspaceIntentSource::UserFolder { root } => WorkspaceIntentSource::UserFolder {
                root: WorkspaceHandedOverProjectRoot::new(root.as_path())?,
            },
        };
        let intent = WorkspaceIntent {
            flow_id: intent.flow_id,
            project_id: intent.project_id,
            source,
            scope: intent.scope,
            agent_identity: intent.agent_identity,
            team: intent.team,
            cancel_mode: intent.cancel_mode,
            owner: intent.owner,
            controller: intent.controller,
            review_parent: intent.review_parent,
            phase_branch: intent.phase_branch,
        };
        if if_absent {
            WorkspaceIntent::ensure(&self.config_dir, intent).await?;
        } else {
            WorkspaceIntent::save(&self.config_dir, intent).await?;
        }
        Ok(ProjectResponse::WorkspaceIntentSaved)
    }

    pub(super) async fn set_workspace_cancel_mode(
        &self,
        flow_id: FlowId,
        cancel_mode: WorkspaceCancelMode,
    ) -> Result<ProjectResponse, ProjectError> {
        if WorkspaceIntent::load(&self.config_dir, flow_id)
            .await?
            .is_none()
        {
            return Err(WorkspaceError::IntentNotFound.into());
        }
        let cancel_mode = match cancel_mode {
            WorkspaceCancelMode::Discard => "discard",
            WorkspaceCancelMode::Archive => "archive",
        };
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(SET_WORKSPACE_INTENT_CANCEL_MODE_SQL, (cancel_mode, flow_id.to_string()))
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        Ok(ProjectResponse::WorkspaceCancelModeSet)
    }
}
