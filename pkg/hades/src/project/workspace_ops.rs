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
    payload: ProjectRequestPayload,
) -> Result<ProjectResponse, ProjectError> {
    let checked_out = if matches!(&payload, ProjectRequestPayload::PrepareMergeBackWorktree { .. }) {
        checked_out_branch(root.clone()).await?
    } else {
        None
    };
    let clean = if matches!(&payload, ProjectRequestPayload::PrepareMergeBackWorktree { .. }) {
        matches!(super::workspace::read_dirty_count(root.clone()).await?, super::workspace::ProjectDirtyCount::Available { files: 0 })
    } else {
        false
    };
    tokio::task::spawn_blocking(move || {
        let root = std::fs::canonicalize(&root).map_err(|source| WorkspaceError::WorkspaceIo {
            path: root.clone(),
            source,
        })?;
        match payload {
            ProjectRequestPayload::PrepareMergeBackWorktree {
                project_id,
                ticket_id,
                stage_number,
                attempt_id,
                worktree_id,
                managed_parent,
                destination_override,
                recorded_takeoff_branch,
            } => {
                merge_back::prepare(
                    &root,
                    checked_out,
                    clean,
                    PrepareMergeBackWorktreeInput {
                        project_id,
                        ticket_id,
                        stage_number,
                        attempt_id,
                        worktree_id,
                        managed_parent,
                        destination_override,
                        recorded_takeoff_branch,
                    },
                )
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
                worktree_id,
                managed_parent,
                recorded_phase_ref_oid,
                returned_commit,
            } => merge_back::cleanup(
                &root,
                CleanupMergeBackInput {
                    project_id,
                    ticket_id,
                    stage_number,
                    worktree_id,
                    managed_parent,
                    recorded_phase_ref_oid,
                    returned_commit,
                },
            ),
            _ => Err(WorkspaceError::LandingHandoffUnavailable.into()),
        }
    })
    .await
    .map_err(WorkspaceError::JobRecordWorker)?
}

impl Actor {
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
