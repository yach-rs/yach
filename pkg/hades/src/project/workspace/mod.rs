use std::error::Error as StdError;
use std::io::Error as IoError;
use std::path::PathBuf;

use crate::labels::project as labels;
use aves::utils::database::DatabaseError;
use thiserror::Error;
use tokio::task::JoinError;

mod agent_repository;
pub(in crate::project) mod change_registration;
pub(crate) mod codeowners;
mod commit_back;
mod execution_effects;
mod file_evidence;
mod git_link;
mod git_reads;
mod hook;
mod hook_landing;
mod hook_release;
mod intent;
mod jj;
mod landing;
mod landing_record;
pub(in crate::project) use landing_record::stage_merge_back_eligibility;
mod landing_worker;
pub(in crate::project) mod merge_back;
pub(crate) mod preserved;
mod publish;
pub(crate) use preserved::logs::{prepare_build_logs, stage_build_logs};
pub(crate) use preserved::store::{ItemKind as PreservedKind, StagedItem, StagedValue, read_preserved};
mod recipient;
pub(super) use publish::PublishedRecord;
pub(in crate::project) use publish::publish_collaborator_archive;
mod record;
mod retention;
pub(in crate::project) mod review_basis;
mod roots;
mod setup;
pub(super) mod task_attribution;
pub(super) mod task_capture;
pub(super) use agent_repository::ensure_agent_repository;
#[cfg(test)]
pub(crate) use commit_back::WorkspaceService;
pub(crate) use commit_back::commit_back;
pub(in crate::project) use file_evidence::read_ticket_file_evidence;
pub(in crate::project) use git_reads::resolve_comparison_base;
pub use git_reads::{
    ProjectBranch, ProjectDirtyCount, ProjectGitHistory, ProjectHistoryCommit, ProjectHistoryEvidence,
    ProjectRefComparison,
};
pub(crate) use git_reads::{checked_out_branch, compare_ref, read_dirty_count, read_history, supported_root};
pub(in crate::project) use hook::confined_dir;
pub(crate) use hook::git_head;
pub(crate) use hook::{YachWorkspaceHook, canonical_execution_blob_uri};
pub(crate) use hook_landing::ExecutionLandingRequest;
pub(super) use hook_release::cleanup_my_day_workspaces;
pub(in crate::project) use hook_release::remove_execution_root;
pub(crate) use intent::WorkspaceAgentIdentity;
pub(crate) use intent::{
    HandedOverProjectRoot, ReviewParent, WorkspaceCancelMode, WorkspaceIntent, WorkspaceIntentSource, WorkspaceOwner,
    WorkspaceOwnerKind, WorkspaceSource,
};
use jj::{archive_landing, checkpoint as checkpoint_jj, discard_workspace, takeoff as takeoff_jj};
pub(in crate::project) use landing::begin as begin_landing;
pub(in crate::project) use landing::record_first_terminal_evidence;
pub(crate) use landing_worker::{LandingWork, run_landing_worker_with_results};
pub(crate) use recipient::issue_record_recipient;
pub(super) use record::RecordReadContext;
pub(crate) use record::read_columns;
pub(crate) use record::{AgentIdentity, JobRecord, JobRecordStore, NodeCorrelation, WorkIdentity};
pub use record::{RecordColumnError, RecordColumns};
pub(crate) use retention::sweep_expired_records;
pub(crate) use roots::{RootAssemblyRecord, RootStore};
pub use setup::{SetupFile, SetupHook, WorkspaceSetupCommand};
pub(crate) use setup::{approve_setup_command, list_setup};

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
    /// Direct merge cannot safely alter the checkout.
    #[error("The direct merge checkout is unsafe")]
    DirectMergeUnsafe,
    /// The recovery checkout does not match any safely resumable state.
    #[error("The merge-back recovery workspace is in an unrecognized state")]
    FallbackStateUnknown,
    /// A branch changed since the merge attempt pinned its inputs.
    #[error("A merge-back recovery branch moved after it was pinned")]
    FallbackRefMoved,
    /// A workspace database operation failed.
    #[error(transparent)]
    Database(#[from] DatabaseError),
    /// A flow has no recorded workspace intent.
    #[error("The workspace intent was not found")]
    IntentNotFound,
    /// This machine is not the recorded owner of the project task.
    #[error("This project task is not owned by this machine")]
    TaskNotOwned,
    /// A routine cannot start for an archived project.
    #[error("{}", labels::PROJECT_ARCHIVED)]
    ProjectArchived,
    /// A workspace filesystem operation failed.
    #[error("A workspace filesystem operation failed")]
    WorkspaceIo {
        path: PathBuf,
        #[source]
        source: IoError,
    },
    /// A workspace scope is not a safe relative path.
    #[error("The workspace scope must stay within the project")]
    ScopeEscapesProject { path: PathBuf },
    /// The handed-over project root is not a directory.
    #[error("The handed-over project root is not a directory")]
    ProjectInvalidDirectory { path: PathBuf },
    /// A persisted root record could not be decoded or validated.
    #[error("The recorded workspace root is invalid")]
    RootRecord(#[source] Box<dyn StdError + Send + Sync>),
    /// A replay attempted to select content outside the recorded scope.
    #[error("A replay scope must be equal to or narrower than its recorded root scope")]
    RootScopeWider,
    /// The requested root record does not exist.
    #[error("The requested workspace root record does not exist")]
    RootRecordNotFound,
    /// A recorded Git commit identity is not a valid jj parent identifier.
    #[error("The recorded Git commit cannot be used as a jj parent")]
    RootGitCommitKeyInvalid,
    /// A jj-lib operation failed while constructing a local execution workspace.
    #[error("The execution-local jj workspace could not be initialized")]
    Jj(#[source] Box<dyn StdError + Send + Sync>),
    /// The repository backing the execution workspace no longer holds an object the workspace records; permanent.
    #[error("The workspace's backing repository no longer holds its commits, so this work cannot land")]
    BackingObjectsMissing(#[source] Box<dyn StdError + Send + Sync>),
    /// A linked execution worktree could not be registered, indexed or removed.
    #[error("The execution Git worktree could not be prepared or removed")]
    GitLink(#[source] Box<dyn StdError + Send + Sync>),
    /// Accessing a workspace path failed.
    #[error("The execution workspace path could not be accessed")]
    JjIo {
        path: PathBuf,
        #[source]
        source: IoError,
    },
    /// A job record operation failed.
    #[error("The landed job record could not be written or removed")]
    JobRecord(#[source] Box<dyn StdError + Send + Sync>),
    /// A job record's execution does not match its root assembly.
    #[error("The job record and root assembly execution identities do not match")]
    JobRecordExecutionMismatch,
    /// An existing landing marker is present but incomplete.
    #[error("The job record has an incomplete landing marker")]
    JobRecordIncompleteMarker,
    /// A landing record was requested before a terminal outcome.
    #[error("A job record requires a terminal flow outcome")]
    JobRecordNonterminal,
    /// The existing-runtime blocking Parquet writer failed to join.
    #[error("The job record writer worker failed")]
    JobRecordWorker(#[source] JoinError),
    /// A record path cannot be represented by the text index schema.
    #[error("The job record location cannot be represented in the local index")]
    JobRecordPathInvalid,
    /// The base commit tracks `.jj`, which jj reserves for its own metadata and cannot check out.
    #[error(
        "The base commit tracks a `.jj` directory, which jj cannot check out. Untrack `.jj` and add it to .gitignore, then start the phase again"
    )]
    BaseTracksJjMetadata,
    /// A frozen publication descriptor is unreadable or structurally invalid.
    #[error("The record publication descriptor is unreadable or corrupt")]
    JobRecordDescriptorInvalid,
    /// A delegated landing disposition conflicts with its already-signed effect.
    #[error("The delegated disposition conflicts with the executor's signed effect")]
    DelegatedDispositionConflict,
    /// A frozen publication descriptor names another execution or format version.
    #[error("The record publication descriptor does not match this execution or format version")]
    JobRecordDescriptorMismatch,
    /// A discarded record's retention deadline has passed.
    #[error("The discarded record's retention period has ended")]
    RecordExpired,
    /// The Machine domain could not return the immutable ciphertext.
    #[error("The encrypted record could not be fetched from the Machine domain")]
    RecordUnavailable(#[source] Box<dyn StdError + Send + Sync>),
    /// The Machine domain could not decrypt the record for this machine.
    #[error("The encrypted record could not be decrypted on this machine")]
    RecordDecrypt(#[source] Box<dyn StdError + Send + Sync>),
    /// Commit-back was asked to process no executions.
    #[error("Commit-back requires at least one execution")]
    CommitBackEmpty,
    /// The execution list contains duplicate identities.
    #[error("Commit-back execution identities must be unique")]
    CommitBackDuplicate,
    /// A retained job archive has already been released.
    #[error("Execution {execution_id} has been released by workspace retention")]
    CommitBackReleased { execution_id: String },
    /// The handed-over project path could not be accessed.
    #[error("The handed-over project directory could not be accessed")]
    CommitBackProject {
        path: PathBuf,
        #[source]
        source: IoError,
    },
    /// The handed-over project path is not a valid directory.
    #[error("The handed-over project path is not a directory")]
    CommitBackProjectInvalid,
    /// Recorded project provenance differs from the caller-authorized project.
    #[error("The archived workspace belongs to a different project directory")]
    CommitBackProjectMismatch,
    /// The durable job record has an unsupported or invalid schema.
    #[error("The durable job record is invalid or unsupported")]
    CommitBackRecordInvalid,
    /// Archived landing identity differs from the durable job record.
    #[error("The archived landing identity differs from its durable job record")]
    CommitBackIdentityMismatch,
    /// Rebased job content contains unresolved tree conflicts.
    #[error("Execution {execution_id} has unresolved conflicts after ordered rebasing")]
    CommitBackConflict { execution_id: String },
    /// The requested local ref name is outside the supported commit-back namespace.
    #[error("The commit-back bookmark must use the yach/ namespace and a valid local name")]
    CommitBackRefInvalid,
    /// The create-only ref already points to unrelated work.
    #[error("The stage ref already points to different work")]
    CommitBackRefOccupied,
    /// The merge-back result belongs to a different attempt.
    #[error("{}", labels::MERGE_BACK_STALE_ATTEMPT)]
    MergeBackStaleAttempt,
    /// Merge-back result evidence is absent.
    #[error("{}", labels::MERGE_BACK_RESULT_MISSING)]
    MergeBackResultMissing,
    /// Merge-back result evidence is malformed.
    #[error("{}", labels::MERGE_BACK_RESULT_INVALID)]
    MergeBackResultInvalid,
    /// The returned commit is not present in the project repository.
    #[error("{}", labels::MERGE_BACK_OBJECT_MISSING)]
    MergeBackObjectMissing,
    /// The destination no longer points to the returned commit.
    #[error("{}", labels::MERGE_BACK_DESTINATION_MOVED)]
    MergeBackDestinationMoved,
    /// The explicitly selected destination branch does not exist.
    #[error("{}", labels::MERGE_BACK_OVERRIDE_MISSING)]
    MergeBackOverrideMissing,
    /// An existing worktree already has a pinned destination.
    #[error("{}", labels::MERGE_BACK_DESTINATION_PINNED)]
    MergeBackDestinationPinned,
    /// No usable destination branch was found.
    #[error("{}", labels::MERGE_BACK_DESTINATION_MISSING)]
    MergeBackDestinationMissing,
    /// The initial checkout did not fully materialize its files.
    #[error("{}", labels::MERGE_BACK_CHECKOUT_INCOMPLETE)]
    MergeBackCheckoutIncomplete,
    /// The project's Git config has no user name or email for the landing commit.
    #[error("{}", labels::COMMIT_IDENTITY_MISSING)]
    CommitIdentityMissing,
    /// Signing was requested and the configured signer failed; no commit was written.
    #[error("{}", labels::COMMIT_SIGNING_FAILED)]
    CommitSigningFailed(#[source] Box<dyn StdError + Send + Sync>),
    /// The handed-over project is not a Git repository.
    #[error("The handed-over project must be a Git repository")]
    ProjectNotGit,
    /// The execution workspace has no working-copy commit.
    #[error("The execution workspace has no working-copy commit")]
    WorkingCopyCommitMissing,
    /// The handed-over project path cannot be represented as valid text.
    #[error("The handed-over project path is not valid UTF-8")]
    HandedOverPathInvalid,
    /// The persisted workspace agent identity is incomplete.
    #[error("The workspace agent identity record is incomplete")]
    AgentIdentityIncomplete,
    /// The execution completed without a landed work identity.
    #[error("This execution has no landed work to commit back")]
    CommitBackNoWork,
    /// A replayed finished callback found no first terminal evidence to validate against.
    #[error("A replayed execution has no recorded finished evidence")]
    FinishedEvidenceMissing,
    /// A replayed finished callback differs from the first recorded terminal evidence.
    #[error("A replayed finished callback does not match its recorded evidence")]
    FinishedEvidenceMismatch,
    /// A stored execution owner is incomplete or names an unknown kind.
    #[error("The workspace execution owner record is incomplete or unknown")]
    ExecutionOwnerInvalid,
    /// Project has not accepted this execution's landing decision.
    #[error("Project has not accepted the execution landing decision")]
    LandingHandoffUnavailable,
    /// Release was requested before the execution's landing was durably recorded; nothing was removed.
    #[error("The execution landing is not recorded, so its workspace cannot be released")]
    LandingIncomplete,
    /// The controller has not confirmed receipt of the delegated result.
    #[error("The delegated result has not yet been received by its controller.")]
    ResultNotAcknowledged,
    /// A different landing decision was requested after the first decision was fixed.
    #[error("The landing decision is already fixed and differs from this request")]
    LandingDecisionFrozen,
    /// Landing was decided before its preparation row existed.
    #[error("The execution has no landing record yet")]
    LandingNotBegun,
    /// The discard clock could not be read; no decision was recorded.
    #[error("The system clock is unavailable for discarded-record retention")]
    RetentionClock,
    /// The frozen discard deadline does not fit the stored time range; no decision was recorded.
    #[error("The discarded-record retention deadline is out of range")]
    RetentionDeadlineOverflow,
    /// The discarded-record retention setting could not be loaded; no decision was recorded.
    #[error("The discarded-record retention setting could not be read")]
    RetentionSettings(#[source] Box<dyn StdError + Send + Sync>),
    /// A prepared record sidecar is unreadable, corrupt, or has an unsupported schema.
    #[error("The prepared record publication data is unreadable or corrupt")]
    PublishPreparedInvalid,
    /// A prepared record sidecar belongs to different plaintext, recipients, or execution.
    #[error("The prepared record publication data does not match this execution")]
    PublishPreparedMismatch,
    /// The Machine domain could not encrypt or import the record.
    #[error("The Machine domain could not encrypt or import the record")]
    PublishMachine(#[source] Box<dyn StdError + Send + Sync>),
    /// A workspace setup file is not valid TOML in the expected shape.
    #[error("A workspace setup file could not be read")]
    SetupFileInvalid {
        path: PathBuf,
        #[source]
        source: Box<dyn StdError + Send + Sync>,
    },
    /// One or more workspace setup commands have not been approved by the user; nothing ran.
    #[error("Workspace setup needs your approval: {pending} command{} waiting in the project's Manage tab", if *.pending == 1 { " is" } else { "s are" })]
    SetupNotApproved { pending: usize },
    /// A workspace setup command did not finish successfully; later commands did not run.
    #[error("Workspace setup command `{command}` failed: {detail}")]
    SetupCommandFailed {
        command: String,
        detail: SetupCommandFailure,
    },
}

/// Why a workspace setup command failed.
#[derive(Debug, Error)]
pub enum SetupCommandFailure {
    /// The shell exited unsuccessfully.
    #[error("exit code {0}")]
    ExitCode(i32),
    /// The command was stopped by a signal.
    #[error("it was stopped by a signal")]
    Signaled,
    /// The command exceeded its deadline.
    #[error("it ran out of time")]
    TimedOut,
    /// The command was cancelled.
    #[error("it was cancelled")]
    Cancelled,
    /// The shell could not start.
    #[error("the shell could not start")]
    SpawnFailed,
    /// The runner lost track of the command.
    #[error("the runner lost track of it")]
    RunnerFailed,
}

impl WorkspaceError {
    pub(crate) const fn rpc_code(&self) -> &'static str {
        match self {
            Self::DirectMergeUnsafe => "direct_merge_unsafe",
            Self::FallbackStateUnknown => "fallback_state_unknown",
            Self::FallbackRefMoved => "fallback_ref_moved",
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
            Self::BackingObjectsMissing(_) => "backing_objects_missing",
            Self::GitLink(_) => "git_link",
            Self::JjIo { .. } => "jj_io",
            Self::JobRecord(_) => "job_record",
            Self::JobRecordExecutionMismatch => "job_record_execution_mismatch",
            Self::DelegatedDispositionConflict => "delegated_disposition_conflict",
            Self::JobRecordIncompleteMarker => "job_record_incomplete_marker",
            Self::JobRecordNonterminal => "job_record_nonterminal",
            Self::JobRecordWorker(_) => "job_record_worker",
            Self::JobRecordPathInvalid => "job_record_path_invalid",
            Self::ProjectArchived => "project_archived",
            Self::BaseTracksJjMetadata => "base_tracks_jj_metadata",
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
            Self::MergeBackStaleAttempt => "merge_back_stale_attempt",
            Self::MergeBackResultMissing => "merge_back_result_missing",
            Self::MergeBackResultInvalid => "merge_back_result_invalid",
            Self::MergeBackObjectMissing => "merge_back_object_missing",
            Self::MergeBackDestinationMoved => "merge_back_destination_moved",
            Self::MergeBackOverrideMissing => "merge_back_override_missing",
            Self::MergeBackDestinationPinned => "merge_back_destination_pinned",
            Self::MergeBackDestinationMissing => "merge_back_destination_missing",
            Self::MergeBackCheckoutIncomplete => "merge_back_checkout_incomplete",
            Self::CommitIdentityMissing => "commit_identity_missing",
            Self::CommitSigningFailed(_) => "commit_signing_failed",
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
            Self::SetupFileInvalid { .. } => "setup_file_invalid",
            Self::SetupNotApproved { .. } => "setup_not_approved",
            Self::SetupCommandFailed { .. } => "setup_command_failed",
        }
    }
}
