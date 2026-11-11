use std::error::Error as StdError;
use std::io::Error as IoError;
use std::path::PathBuf;

use aves::utils::database::DatabaseError;
use thiserror::Error;
use tokio::task::JoinError;

use crate::application_ui::labels::workspace as labels;

mod commit_back;
mod hook;
mod intent;
mod jj;
mod record;
mod roots;
#[cfg(test)]
pub(crate) use commit_back::WorkspaceService;
pub(crate) use commit_back::commit_back;
pub(crate) use hook::YachWorkspaceHook;
pub(crate) use hook::git_head;
pub(crate) use intent::WorkspaceAgentIdentity;
pub(crate) use intent::{HandedOverProjectRoot, WorkspaceCancelMode, WorkspaceIntent, WorkspaceIntentSource};
use jj::{archive_landing, checkpoint as checkpoint_jj, discard_workspace, takeoff as takeoff_jj};
pub use record::RecordColumns;
pub(crate) use record::read_columns;
pub(crate) use record::{AgentIdentity, JobRecord, JobRecordStore, NodeCorrelation, WorkIdentity};
pub(crate) use roots::{RootAssemblyRecord, RootStore};

pub(crate) const JOB_RECORDS_SQL: &str = include_str!("queries/0005_job_records.sql");
pub(crate) const WORKSPACE_ROOTS_SQL: &str = include_str!("queries/0006_workspace_roots.sql");
pub(crate) const ROOT_RECORD_SAVE_SQL: &str = include_str!("queries/root_record_save.sql");
pub(crate) const ROOT_RECORD_GET_SQL: &str = include_str!("queries/root_record_get.sql");
pub(crate) const ROOT_RECORDS_DELETE_EXECUTION_SQL: &str = include_str!("queries/root_records_delete_execution.sql");
pub(crate) const LOAD_EXECUTION_ROOT_SQL: &str = include_str!("queries/load_execution_root.sql");
pub(crate) const GET_JOB_LANDING_SQL: &str = include_str!("queries/job_landing_get.sql");
pub(crate) const INSERT_JOB_LANDING_SQL: &str = include_str!("queries/job_landing_insert.sql");
pub(crate) const DELETE_JOB_RECORD_SQL: &str = include_str!("queries/job_record_delete.sql");
pub(crate) const JOB_RECORD_ROOT_SCOPE_SQL: &str = include_str!("queries/0007_job_record_root_scope.sql");
pub(crate) const WORKSPACE_INTENT_IDENTITY_SQL: &str = include_str!("queries/0008_workspace_intent_identity.sql");
pub(crate) const CHECKPOINTS_SQL: &str = include_str!("queries/0009_workspace_checkpoints.sql");
pub(crate) const WORKSPACE_INTENT_CANCEL_MODE_SQL: &str = include_str!("queries/0012_workspace_intent_cancel_mode.sql");
pub(crate) const SET_WORKSPACE_INTENT_CANCEL_MODE_SQL: &str =
    include_str!("queries/set_workspace_intent_cancel_mode.sql");
const SAVE_CHECKPOINT_SQL: &str = include_str!("queries/save_workspace_checkpoint.sql");
const LOAD_CHECKPOINT_SQL: &str = include_str!("queries/load_workspace_checkpoint.sql");
const DELETE_CHECKPOINT_SQL: &str = include_str!("queries/delete_workspace_checkpoint.sql");
pub(crate) const COMMIT_BACK_JOB_GET_SQL: &str = include_str!("queries/commit_back_job_get.sql");

/// A typed failure from a project workspace operation.
#[derive(Debug, Error)]
pub enum WorkspaceError {
    /// A workspace database operation failed.
    #[error(transparent)]
    Database(#[from] DatabaseError),
    /// A flow has no recorded workspace intent.
    #[error("{}", labels::INTENT_NOT_FOUND)]
    IntentNotFound,
    /// A workspace filesystem operation failed.
    #[error("{}", labels::WORKSPACE_IO_FAILED)]
    WorkspaceIo {
        path: PathBuf,
        #[source]
        source: IoError,
    },
    /// A workspace scope is not a safe relative path.
    #[error("{}", labels::SCOPE_ESCAPES_PROJECT)]
    ScopeEscapesProject { path: PathBuf },
    /// The handed-over project root is not a directory.
    #[error("{}", labels::PROJECT_INVALID_DIRECTORY)]
    ProjectInvalidDirectory { path: PathBuf },
    /// A persisted root record could not be decoded or validated.
    #[error("{}", labels::ROOT_RECORD_INVALID)]
    RootRecord(#[source] Box<dyn StdError + Send + Sync>),
    /// A replay attempted to select content outside the recorded scope.
    #[error("{}", labels::ROOT_SCOPE_WIDER)]
    RootScopeWider,
    /// The requested root record does not exist.
    #[error("{}", labels::ROOT_RECORD_NOT_FOUND)]
    RootRecordNotFound,
    /// A recorded Git commit identity is not a valid jj parent identifier.
    #[error("{}", labels::ROOT_GIT_COMMIT_KEY_INVALID)]
    RootGitCommitKeyInvalid,
    /// A jj-lib operation failed while constructing a local execution workspace.
    #[error("{}", labels::JJ_FAILED)]
    Jj(#[source] Box<dyn StdError + Send + Sync>),
    /// Accessing a workspace path failed.
    #[error("{}", labels::JJ_IO_FAILED)]
    JjIo {
        path: PathBuf,
        #[source]
        source: IoError,
    },
    /// A job record operation failed.
    #[error("{}", labels::JOB_RECORD_FAILED)]
    JobRecord(#[source] Box<dyn StdError + Send + Sync>),
    /// A job record's execution does not match its root assembly.
    #[error("{}", labels::JOB_RECORD_EXECUTION_MISMATCH)]
    JobRecordExecutionMismatch,
    /// An existing landing marker is present but incomplete.
    #[error("{}", labels::JOB_RECORD_INCOMPLETE_MARKER)]
    JobRecordIncompleteMarker,
    /// A landing record was requested before a terminal outcome.
    #[error("{}", labels::JOB_RECORD_NONTERMINAL)]
    JobRecordNonterminal,
    /// The existing-runtime blocking Parquet writer failed to join.
    #[error("{}", labels::JOB_RECORD_WORKER_FAILED)]
    JobRecordWorker(#[source] JoinError),
    /// A record path cannot be represented by the text index schema.
    #[error("{}", labels::JOB_RECORD_PATH_INVALID)]
    JobRecordPathInvalid,
    /// Commit-back was asked to process no executions.
    #[error("{}", labels::COMMIT_BACK_EMPTY)]
    CommitBackEmpty,
    /// The execution list contains duplicate identities.
    #[error("{}", labels::COMMIT_BACK_DUPLICATE)]
    CommitBackDuplicate,
    /// A retained job archive has already been released.
    #[error("{}", labels::commit_back_released(.execution_id))]
    CommitBackReleased { execution_id: String },
    /// The handed-over project path could not be accessed.
    #[error("{}", labels::COMMIT_BACK_PROJECT)]
    CommitBackProject {
        path: PathBuf,
        #[source]
        source: IoError,
    },
    /// The handed-over project path is not a valid directory.
    #[error("{}", labels::COMMIT_BACK_PROJECT_INVALID)]
    CommitBackProjectInvalid,
    /// Recorded project provenance differs from the caller-authorized project.
    #[error("{}", labels::COMMIT_BACK_PROJECT_MISMATCH)]
    CommitBackProjectMismatch,
    /// The durable job record has an unsupported or invalid schema.
    #[error("{}", labels::COMMIT_BACK_RECORD_INVALID)]
    CommitBackRecordInvalid,
    /// Archived landing identity differs from the durable job record.
    #[error("{}", labels::COMMIT_BACK_IDENTITY_MISMATCH)]
    CommitBackIdentityMismatch,
    /// Rebased job content contains unresolved tree conflicts.
    #[error("{}", labels::commit_back_conflict(.execution_id))]
    CommitBackConflict { execution_id: String },
    /// The requested local ref name is outside the supported commit-back namespace.
    #[error("{}", labels::COMMIT_BACK_REF_INVALID)]
    CommitBackRefInvalid,
    /// The create-only ref already points to unrelated work.
    #[error("{}", labels::COMMIT_BACK_REF_OCCUPIED)]
    CommitBackRefOccupied,
    /// The handed-over project is not a Git repository.
    #[error("{}", labels::PROJECT_NOT_GIT)]
    ProjectNotGit,
    /// The execution workspace has no working-copy commit.
    #[error("{}", labels::WORKING_COPY_COMMIT_MISSING)]
    WorkingCopyCommitMissing,
    /// The handed-over project path cannot be represented as valid text.
    #[error("{}", labels::HANDED_OVER_PATH_INVALID)]
    HandedOverPathInvalid,
    /// The persisted workspace agent identity is incomplete.
    #[error("{}", labels::AGENT_IDENTITY_INCOMPLETE)]
    AgentIdentityIncomplete,
    /// The execution completed without a landed work identity.
    #[error("{}", labels::COMMIT_BACK_NO_WORK)]
    CommitBackNoWork,
}

impl WorkspaceError {
    pub(crate) const fn rpc_code(&self) -> &'static str {
        match self {
            Self::Database(_) => "database",
            Self::IntentNotFound => "intent_not_found",
            Self::WorkspaceIo { .. } => "workspace_io",
            Self::ScopeEscapesProject { .. } => "scope_escapes_project",
            Self::ProjectInvalidDirectory { .. } => "project_invalid_directory",
            Self::RootRecord(_) => "root_record",
            Self::RootScopeWider => "root_scope_wider",
            Self::RootRecordNotFound => "root_record_not_found",
            Self::RootGitCommitKeyInvalid => "root_git_commit_key_invalid",
            Self::Jj(_) => "jj",
            Self::JjIo { .. } => "jj_io",
            Self::JobRecord(_) => "job_record",
            Self::JobRecordExecutionMismatch => "job_record_execution_mismatch",
            Self::JobRecordIncompleteMarker => "job_record_incomplete_marker",
            Self::JobRecordNonterminal => "job_record_nonterminal",
            Self::JobRecordWorker(_) => "job_record_worker",
            Self::JobRecordPathInvalid => "job_record_path_invalid",
            Self::CommitBackEmpty => "commit_back_empty",
            Self::CommitBackDuplicate => "commit_back_duplicate",
            Self::CommitBackReleased { .. } => "commit_back_released",
            Self::CommitBackProject { .. } => "commit_back_project",
            Self::CommitBackProjectInvalid => "commit_back_project_invalid",
            Self::CommitBackProjectMismatch => "commit_back_project_mismatch",
            Self::CommitBackRecordInvalid => "commit_back_record_invalid",
            Self::CommitBackIdentityMismatch => "commit_back_identity_mismatch",
            Self::CommitBackConflict { .. } => "commit_back_conflict",
            Self::CommitBackRefInvalid => "commit_back_ref_invalid",
            Self::CommitBackRefOccupied => "commit_back_ref_occupied",
            Self::ProjectNotGit => "project_not_git",
            Self::WorkingCopyCommitMissing => "working_copy_commit_missing",
            Self::HandedOverPathInvalid => "handed_over_path_invalid",
            Self::AgentIdentityIncomplete => "agent_identity_incomplete",
            Self::CommitBackNoWork => "commit_back_no_work",
        }
    }
}
