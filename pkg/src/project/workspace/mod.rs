use std::error::Error as StdError;
use std::io::Error as IoError;
use std::path::PathBuf;

use aves::utils::database::DatabaseError;
use thiserror::Error;
use tokio::task::JoinError;

use crate::application_ui::labels::workspace as labels;

mod agent_repository;
mod caches;
pub(crate) mod codeowners;
mod commit_back;
mod execution_effects;
mod git_link;
mod git_reads;
mod hook;
mod hook_landing;
mod hook_release;
mod intent;
mod jj;
mod landing;
mod landing_record;
mod landing_worker;
mod publish;
mod recipient;
pub(super) use publish::PublishedRecord;
mod record;
mod retention;
mod roots;
pub(super) use agent_repository::ensure_agent_repository;
#[cfg(test)]
pub(crate) use commit_back::WorkspaceService;
pub(crate) use commit_back::commit_back;
pub use git_reads::{ProjectDirtyCount, ProjectGitHistory, ProjectHistoryEvidence, ProjectRefComparison};
pub(crate) use git_reads::{checked_out_branch, compare_ref, read_dirty_count, read_history, supported_root};
pub(crate) use hook::git_head;
pub(crate) use hook::{YachWorkspaceHook, canonical_execution_blob_uri};
pub(crate) use hook_landing::ExecutionLandingRequest;
pub(crate) use intent::WorkspaceAgentIdentity;
pub(crate) use intent::{
    HandedOverProjectRoot, ReviewParent, WorkspaceCancelMode, WorkspaceIntent, WorkspaceIntentSource, WorkspaceOwner,
    WorkspaceOwnerKind, WorkspaceSource,
};
use jj::{archive_landing, checkpoint as checkpoint_jj, discard_workspace, takeoff as takeoff_jj};
pub(in crate::project) use landing::begin as begin_landing;
pub(in crate::project) use landing::record_first_terminal_evidence;
pub(crate) use landing_worker::run_landing_worker_with_results;
pub(crate) use recipient::issue_record_recipient;
pub use record::RecordColumns;
pub(super) use record::RecordReadContext;
pub(crate) use record::read_columns;
pub(crate) use record::{AgentIdentity, JobRecord, JobRecordStore, NodeCorrelation, WorkIdentity};
pub(crate) use retention::sweep_expired_records;
pub(crate) use roots::{RootAssemblyRecord, RootStore};

pub(crate) const ROOT_RECORD_SAVE_SQL: &str = include_str!("queries/root_record_save.sql");
pub(crate) const ROOT_RECORD_GET_SQL: &str = include_str!("queries/root_record_get.sql");
pub(crate) const ROOT_RECORDS_DELETE_EXECUTION_SQL: &str = include_str!("queries/root_records_delete_execution.sql");
pub(crate) const LOAD_EXECUTION_ROOT_SQL: &str = include_str!("queries/load_execution_root.sql");
pub(crate) const GET_JOB_LANDING_SQL: &str = include_str!("queries/job_landing_get.sql");
pub(crate) const INSERT_JOB_LANDING_SQL: &str = include_str!("queries/job_landing_insert.sql");
pub(crate) const SET_WORKSPACE_INTENT_CANCEL_MODE_SQL: &str =
    include_str!("queries/set_workspace_intent_cancel_mode.sql");
const SAVE_CHECKPOINT_SQL: &str = include_str!("queries/save_workspace_checkpoint.sql");
const LOAD_CHECKPOINT_SQL: &str = include_str!("queries/load_workspace_checkpoint.sql");
const DELETE_CHECKPOINT_SQL: &str = include_str!("queries/delete_workspace_checkpoint.sql");
const INSERT_FINISHED_EVIDENCE_SQL: &str = include_str!("queries/insert_finished_evidence.sql");
const LOAD_FINISHED_EVIDENCE_SQL: &str = include_str!("queries/load_finished_evidence.sql");
pub(crate) const COMMIT_BACK_JOB_GET_SQL: &str = include_str!("queries/commit_back_job_get.sql");
pub(crate) const JOB_DESCRIPTOR_GET_SQL: &str = include_str!("queries/job_record_descriptor_get.sql");

/// A typed failure from a project workspace operation.
#[derive(Debug, Error)]
pub enum WorkspaceError {
    /// A workspace database operation failed.
    #[error(transparent)]
    Database(#[from] DatabaseError),
    /// A flow has no recorded workspace intent.
    #[error("{}", labels::INTENT_NOT_FOUND)]
    IntentNotFound,
    /// This machine is not the recorded owner of the project task.
    #[error("{}", labels::TASK_NOT_OWNED)]
    TaskNotOwned,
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
    /// A linked execution worktree could not be registered, indexed or removed.
    #[error("{}", labels::GIT_LINK_FAILED)]
    GitLink(#[source] Box<dyn StdError + Send + Sync>),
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
    /// A frozen publication descriptor is unreadable or structurally invalid.
    #[error("{}", labels::JOB_RECORD_DESCRIPTOR_INVALID)]
    JobRecordDescriptorInvalid,
    /// A delegated landing disposition conflicts with its already-signed effect.
    #[error("{}", labels::DELEGATED_DISPOSITION_CONFLICT)]
    DelegatedDispositionConflict,
    /// A frozen publication descriptor names another execution or format version.
    #[error("{}", labels::JOB_RECORD_DESCRIPTOR_MISMATCH)]
    JobRecordDescriptorMismatch,
    /// A discarded record's retention deadline has passed.
    #[error("{}", labels::RECORD_EXPIRED)]
    RecordExpired,
    /// The Machine domain could not return the immutable ciphertext.
    #[error("{}", labels::RECORD_UNAVAILABLE)]
    RecordUnavailable(#[source] Box<dyn StdError + Send + Sync>),
    /// The Machine domain could not decrypt the record for this machine.
    #[error("{}", labels::RECORD_DECRYPT_FAILED)]
    RecordDecrypt(#[source] Box<dyn StdError + Send + Sync>),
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
    /// A replayed finished callback found no first terminal evidence to validate against.
    #[error("{}", labels::FINISHED_EVIDENCE_MISSING)]
    FinishedEvidenceMissing,
    /// A replayed finished callback differs from the first recorded terminal evidence.
    #[error("{}", labels::FINISHED_EVIDENCE_MISMATCH)]
    FinishedEvidenceMismatch,
    /// A stored execution owner is incomplete or names an unknown kind.
    #[error("{}", labels::EXECUTION_OWNER_INVALID)]
    ExecutionOwnerInvalid,
    /// Project has not accepted this execution's landing decision.
    #[error("{}", labels::LANDING_HANDOFF_UNAVAILABLE)]
    LandingHandoffUnavailable,
    /// Release was requested before the execution's landing was durably recorded; nothing was removed.
    #[error("{}", labels::LANDING_INCOMPLETE)]
    LandingIncomplete,
    /// The controller has not confirmed receipt of the delegated result.
    #[error("{}", labels::RESULT_NOT_ACKNOWLEDGED)]
    ResultNotAcknowledged,
    /// A different landing decision was requested after the first decision was fixed.
    #[error("{}", labels::LANDING_DECISION_FROZEN)]
    LandingDecisionFrozen,
    /// Landing was decided before its preparation row existed.
    #[error("{}", labels::LANDING_NOT_BEGUN)]
    LandingNotBegun,
    /// The discard clock could not be read; no decision was recorded.
    #[error("{}", labels::RETENTION_CLOCK_INVALID)]
    RetentionClock,
    /// The frozen discard deadline does not fit the stored time range; no decision was recorded.
    #[error("{}", labels::RETENTION_DEADLINE_OVERFLOW)]
    RetentionDeadlineOverflow,
    /// The discarded-record retention setting could not be loaded; no decision was recorded.
    #[error("{}", labels::RETENTION_SETTINGS_UNAVAILABLE)]
    RetentionSettings(#[source] Box<dyn StdError + Send + Sync>),
    /// A prepared record sidecar is unreadable, corrupt, or has an unsupported schema.
    #[error("{}", labels::PUBLISH_PREPARED_INVALID)]
    PublishPreparedInvalid,
    /// A prepared record sidecar belongs to different plaintext, recipients, or execution.
    #[error("{}", labels::PUBLISH_PREPARED_MISMATCH)]
    PublishPreparedMismatch,
    /// The Machine domain could not encrypt or import the record.
    #[error("{}", labels::PUBLISH_MACHINE_FAILED)]
    PublishMachine(#[source] Box<dyn StdError + Send + Sync>),
}

impl WorkspaceError {
    pub(crate) const fn rpc_code(&self) -> &'static str {
        match self {
            Self::Database(_) => "database",
            Self::IntentNotFound => "intent_not_found",
            Self::TaskNotOwned => "task_not_owned",
            Self::WorkspaceIo { .. } => "workspace_io",
            Self::ScopeEscapesProject { .. } => "scope_escapes_project",
            Self::ProjectInvalidDirectory { .. } => "project_invalid_directory",
            Self::RootRecord(_) => "root_record",
            Self::RootScopeWider => "root_scope_wider",
            Self::RootRecordNotFound => "root_record_not_found",
            Self::RootGitCommitKeyInvalid => "root_git_commit_key_invalid",
            Self::Jj(_) => "jj",
            Self::GitLink(_) => "git_link",
            Self::JjIo { .. } => "jj_io",
            Self::JobRecord(_) => "job_record",
            Self::JobRecordExecutionMismatch => "job_record_execution_mismatch",
            Self::DelegatedDispositionConflict => "delegated_disposition_conflict",
            Self::JobRecordIncompleteMarker => "job_record_incomplete_marker",
            Self::JobRecordNonterminal => "job_record_nonterminal",
            Self::JobRecordWorker(_) => "job_record_worker",
            Self::JobRecordPathInvalid => "job_record_path_invalid",
            Self::JobRecordDescriptorInvalid => "job_record_descriptor_invalid",
            Self::JobRecordDescriptorMismatch => "job_record_descriptor_mismatch",
            Self::RecordExpired => "record_expired",
            Self::RecordUnavailable(_) => "record_unavailable",
            Self::RecordDecrypt(_) => "record_decrypt",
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
            Self::FinishedEvidenceMissing => "finished_evidence_missing",
            Self::FinishedEvidenceMismatch => "finished_evidence_mismatch",
            Self::ExecutionOwnerInvalid => "execution_owner_invalid",
            Self::LandingHandoffUnavailable => "landing_handoff_unavailable",
            Self::LandingIncomplete => "landing_incomplete",
            Self::ResultNotAcknowledged => "result_not_acknowledged",
            Self::LandingDecisionFrozen => "landing_decision_frozen",
            Self::LandingNotBegun => "landing_not_begun",
            Self::PublishPreparedInvalid => "publish_prepared_invalid",
            Self::PublishPreparedMismatch => "publish_prepared_mismatch",
            Self::PublishMachine(_) => "publish_machine",
            Self::RetentionClock => "retention_clock",
            Self::RetentionDeadlineOverflow => "retention_deadline_overflow",
            Self::RetentionSettings(_) => "retention_settings",
        }
    }
}
