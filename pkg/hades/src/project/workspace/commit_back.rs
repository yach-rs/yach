use std::collections::HashSet;
use std::error::Error as StdError;
use std::fs::File;
use std::path::{Path, PathBuf};

use arrow::array::{Array as _, StringArray};
use arrow::record_batch::RecordBatch;
use aves::flow::FlowExecutionId;
use aves::utils::database::connect_database;
use gix::ObjectId;
use gix::config::tree::Committer;
use gix::refs::transaction::PreviousValue;
use jj_lib::backend::{ChangeId, CommitId};
use jj_lib::commit::Commit;
use jj_lib::git;
use jj_lib::object_id::ObjectId as _;
use jj_lib::ref_name::RefNameBuf;
use jj_lib::repo::{MutableRepo, Repo as _};
use jj_lib::rewrite::CommitRewriter;
use jj_lib::settings::UserSettings;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use tokio::runtime::Handle;

use crate::utils::database::open_local_db;

use super::jj::{JjLanding, load_landing, load_workspace_for_landing};
use super::{COMMIT_BACK_JOB_GET_SQL, RootAssemblyRecord, WorkspaceError};

/// Provenance-checked archive inputs for the subsequent commit-back stage.
#[derive(Clone, Debug)]
struct ValidatedJob {
    execution_id: FlowExecutionId,
    archive_path: PathBuf,
    commit_id: CommitId,
    change_id: ChangeId,
    git_baseline: Option<String>,
    project_path: PathBuf,
}

/// The ordered commit IDs staged against the project's shared Git object store.
#[derive(Clone, Debug)]
struct StagedSeries {
    commits: Vec<CommitId>,
    final_commit_id: CommitId,
}

/// The local project ref created by an ordered commit-back operation.
#[derive(Clone, Debug)]
pub(crate) struct CommitBackResult {
    pub(crate) local_ref: RefNameBuf,
    pub(crate) commits: Vec<CommitId>,
    pub(crate) final_commit_id: CommitId,
    pub(crate) git_baseline: Option<String>,
    pub(crate) already_done: bool,
}

/// Lands selected archives as a create-only ref in the explicitly supplied project.
pub(crate) async fn commit_back(
    config_dir: &Path,
    settings: &UserSettings,
    project_path: &Path,
    execution_ids: &[FlowExecutionId],
    requested_ref: Option<&str>,
) -> Result<CommitBackResult, WorkspaceError> {
    let jobs = load_validated_jobs(config_dir, project_path, execution_ids).await?;
    let first_job = jobs.first().ok_or(WorkspaceError::CommitBackEmpty)?.clone();
    let local_ref = requested_ref
        .map(validate_commit_back_ref)
        .transpose()?
        .unwrap_or_else(|| {
            let name = ["yach/commit-back/", &hex_id(&first_job.execution_id.to_string())].concat();
            RefNameBuf::from(name)
        });
    let staged = stage_validated_series(settings, jobs).await?;
    let git_baseline = first_job.git_baseline.clone();
    let already_done = publish_staged_ref(settings, first_job, local_ref.clone(), staged.clone()).await?;
    Ok(CommitBackResult {
        local_ref,
        commits: staged.commits,
        final_commit_id: staged.final_commit_id,
        git_baseline,
        already_done,
    })
}

#[cfg(test)]
pub(crate) struct WorkspaceService {
    config_dir: PathBuf,
    settings: UserSettings,
}

#[cfg(test)]
impl WorkspaceService {
    pub(crate) fn new(config_dir: PathBuf, settings: UserSettings) -> Self {
        Self { config_dir, settings }
    }

    pub(crate) async fn commit_back(
        &self,
        project_path: &Path,
        execution_ids: &[FlowExecutionId],
        requested_ref: Option<&str>,
    ) -> Result<CommitBackResult, WorkspaceError> {
        commit_back(
            &self.config_dir,
            &self.settings,
            project_path,
            execution_ids,
            requested_ref,
        )
        .await
    }
}

fn validate_commit_back_ref(name: &str) -> Result<RefNameBuf, WorkspaceError> {
    let valid = name.starts_with("yach/")
        && !name.ends_with('/')
        && !name.contains("//")
        && !name.contains("..")
        && name.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with('.')
                && !part.ends_with(".lock")
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        });
    if valid {
        Ok(RefNameBuf::from(name))
    } else {
        Err(WorkspaceError::CommitBackRefInvalid)
    }
}

/// Retains one execution's capture chain without changing any existing ref.
pub(super) async fn retain_task_history(
    settings: &UserSettings,
    project: &Path,
    ticket: &str,
    stage: u32,
    execution: FlowExecutionId,
    head: &str,
) -> Result<(), WorkspaceError> {
    let name = [
        "yach/task-history/",
        ticket,
        "/",
        &stage.to_string(),
        "/",
        &execution.to_string(),
    ]
    .concat();
    let local_ref = validate_commit_back_ref(&name)?;
    let project = project.to_path_buf();
    let head = head.to_owned();
    let settings = settings.clone();
    tokio::task::spawn_blocking(move || {
        let mut repo = gix::open(&project).map_err(commit_back_error)?;
        {
            let mut config = repo.config_snapshot_mut();
            config
                .set_value(&Committer::NAME, settings.user_name())
                .map_err(commit_back_error)?;
            config
                .set_value(&Committer::EMAIL, settings.user_email())
                .map_err(commit_back_error)?;
            config.commit().map_err(commit_back_error)?;
        }
        let commit = ObjectId::from_hex(head.as_bytes()).map_err(commit_back_error)?;
        repo.find_commit(commit).map_err(commit_back_error)?;
        let name = ["refs/heads/", local_ref.as_str()].concat();
        match repo.reference(
            name.as_str(),
            commit,
            PreviousValue::MustNotExist,
            "retain task history",
        ) {
            Ok(_) => Ok(()),
            Err(error) => match repo
                .try_find_reference(name.as_str())
                .map_err(commit_back_error)?
            {
                Some(reference) if reference.try_id().is_some_and(|id| id.detach() == commit) => Ok(()),
                Some(_) => Err(WorkspaceError::CommitBackRefOccupied),
                None => Err(commit_back_error(error)),
            },
        }
    })
    .await
    .map_err(WorkspaceError::JobRecordWorker)?
}

async fn publish_staged_ref(
    settings: &UserSettings,
    first_job: ValidatedJob,
    local_ref: RefNameBuf,
    staged: StagedSeries,
) -> Result<bool, WorkspaceError> {
    let settings = settings.clone();
    tokio::task::spawn_blocking(move || {
        let project =
            std::fs::canonicalize(&first_job.project_path).map_err(|source| WorkspaceError::CommitBackProject {
                path: first_job.project_path.clone(),
                source,
            })?;
        if !project.is_dir() {
            return Err(WorkspaceError::CommitBackProjectInvalid);
        }
        let mut repo = gix::open(&project).map_err(commit_back_error)?;
        {
            let mut config = repo.config_snapshot_mut();
            config
                .set_value(&Committer::NAME, settings.user_name())
                .map_err(commit_back_error)?;
            config
                .set_value(&Committer::EMAIL, settings.user_email())
                .map_err(commit_back_error)?;
            config.commit().map_err(commit_back_error)?;
        }
        let commit = ObjectId::from_hex(staged.final_commit_id.hex().as_bytes()).map_err(commit_back_error)?;
        repo.find_commit(commit).map_err(commit_back_error)?;
        let name = ["refs/heads/", local_ref.as_str()].concat();
        match repo.reference(
            name.as_str(),
            commit,
            PreviousValue::MustNotExist,
            "commit back ordered executions",
        ) {
            Ok(_) => Ok(false),
            Err(error) => match repo
                .try_find_reference(name.as_str())
                .map_err(commit_back_error)?
            {
                Some(reference) if reference.try_id().is_some_and(|id| id.detach() == commit) => Ok(true),
                Some(_) => Err(WorkspaceError::CommitBackRefOccupied),
                None => Err(commit_back_error(error)),
            },
        }
    })
    .await
    .map_err(commit_back_error)?
}

/// Loads and validates archives in caller-provided ticket order.
async fn load_validated_jobs(
    config_dir: &Path,
    project_path: &Path,
    execution_ids: &[FlowExecutionId],
) -> Result<Vec<ValidatedJob>, WorkspaceError> {
    if execution_ids.is_empty() {
        return Err(WorkspaceError::CommitBackEmpty);
    }
    let mut seen = HashSet::new();
    if execution_ids.iter().any(|id| !seen.insert(id.to_string())) {
        return Err(WorkspaceError::CommitBackDuplicate);
    }
    let project = project_path.to_path_buf();
    let config = config_dir.to_path_buf();
    let execution_ids = execution_ids.to_vec();
    let runtime = Handle::try_current().map_err(commit_back_error)?;
    tokio::task::spawn_blocking(move || {
        let project = std::fs::canonicalize(&project).map_err(|source| WorkspaceError::CommitBackProject {
            path: project.clone(),
            source,
        })?;
        if !project.is_dir() {
            return Err(WorkspaceError::CommitBackProjectInvalid);
        }
        runtime.block_on(load_jobs(&config, &project, &execution_ids))
    })
    .await
    .map_err(WorkspaceError::JobRecordWorker)?
}

async fn load_jobs(
    config_dir: &Path,
    project_path: &Path,
    execution_ids: &[FlowExecutionId],
) -> Result<Vec<ValidatedJob>, WorkspaceError> {
    let db = open_local_db(config_dir).await?;
    let connection = connect_database(&db).await?;
    if project_path.to_str().is_none() {
        return Err(WorkspaceError::CommitBackProjectInvalid);
    }
    let mut result = Vec::with_capacity(execution_ids.len());
    for execution_id in execution_ids {
        let execution_text = execution_id.to_string();
        let mut rows = connection
            .query(COMMIT_BACK_JOB_GET_SQL, (execution_text.as_str(),))
            .await
            .map_err(record_error)?;
        let row = rows
            .next()
            .await
            .map_err(record_error)?
            .ok_or_else(|| WorkspaceError::CommitBackReleased {
                execution_id: execution_text.clone(),
            })?;
        let flow_text = row.get::<String>(0).map_err(record_error)?;
        let record_path = PathBuf::from(row.get::<String>(1).map_err(record_error)?);
        if row.get::<i64>(2).map_err(record_error)? != 1 {
            return Err(WorkspaceError::JobRecordIncompleteMarker);
        }
        let mut expected_record_path = config_dir.join("job_records").join(hex_id(&execution_text));
        expected_record_path.set_extension("parquet");
        if record_path != expected_record_path {
            return Err(WorkspaceError::CommitBackRecordInvalid);
        }
        let mut batches = ParquetRecordBatchReaderBuilder::try_new(File::open(&record_path).map_err(record_error)?)
            .map_err(record_error)?
            .build()
            .map_err(record_error)?;
        let batch = batches
            .next()
            .ok_or(WorkspaceError::CommitBackRecordInvalid)?
            .map_err(record_error)?;
        let (record_execution, record_flow, root): (String, String, RootAssemblyRecord) = read_record(&batch)?;
        if record_column(&batch, "work_state_id").is_err() {
            return Err(WorkspaceError::CommitBackNoWork);
        }
        if record_execution != execution_text || record_flow != flow_text {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        let flow_id = root.flow_id;
        if root.execution_id != *execution_id || flow_text != flow_id.to_string() {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        let root_project =
            std::fs::canonicalize(&root.project_root).map_err(|source| WorkspaceError::CommitBackProject {
                path: root.project_root.clone(),
                source,
            })?;
        if root_project != project_path {
            return Err(WorkspaceError::CommitBackProjectMismatch);
        }
        let archive = config_dir.join("work").join(&execution_text);
        let metadata = std::fs::symlink_metadata(&archive).map_err(|_| WorkspaceError::CommitBackReleased {
            execution_id: execution_text.clone(),
        })?;
        if !metadata.is_dir() {
            return Err(WorkspaceError::CommitBackReleased {
                execution_id: execution_text,
            });
        }
        let JjLanding { change_id, commit_id } = load_landing(&archive.join("landing.json"))?;
        if commit_id.hex() != record_column(&batch, "work_state_id")?
            || change_id.hex() != record_column(&batch, "work_logical_id")?
            || execution_text != record_column(&batch, "work_physical_id")?
        {
            return Err(WorkspaceError::CommitBackIdentityMismatch);
        }
        result.push(ValidatedJob {
            execution_id: *execution_id,
            archive_path: archive,
            commit_id,
            change_id,
            git_baseline: Some(root.commit_id),
            project_path: root_project,
        });
    }
    Ok(result)
}

/// Replays the validated commits in order inside the first archived workspace.
/// No working-copy snapshot or checkout is performed; transaction writes are
/// stored in the project's shared Git object store.
async fn stage_validated_series(
    settings: &UserSettings,
    jobs: Vec<ValidatedJob>,
) -> Result<StagedSeries, WorkspaceError> {
    let settings = settings.clone();
    let runtime = Handle::try_current().map_err(commit_back_error)?;
    tokio::task::spawn_blocking(move || runtime.block_on(stage_series(&settings, jobs)))
        .await
        .map_err(WorkspaceError::JobRecordWorker)?
}

async fn stage_series(settings: &UserSettings, jobs: Vec<ValidatedJob>) -> Result<StagedSeries, WorkspaceError> {
    let first = jobs.first().ok_or(WorkspaceError::CommitBackEmpty)?;
    let (_, repo) = load_workspace_for_landing(settings, &first.archive_path).await?;
    let mut transaction = repo.start_transaction();
    let mut current = transaction
        .repo()
        .store()
        .get_commit_async(&first.commit_id)
        .await
        .map_err(commit_back_error)?;
    if current.change_id() != &first.change_id {
        return Err(WorkspaceError::CommitBackIdentityMismatch);
    }
    ensure_no_conflicts(&current, &first.execution_id)?;
    let mut commits = vec![current.id().clone()];

    for job in jobs.iter().skip(1) {
        import_job_commit(transaction.repo_mut(), job).await?;
        let old_commit = transaction
            .repo()
            .store()
            .get_commit_async(&job.commit_id)
            .await
            .map_err(commit_back_error)?;
        if old_commit.change_id() != &job.change_id {
            return Err(WorkspaceError::CommitBackIdentityMismatch);
        }
        transaction
            .repo_mut()
            .add_head(&old_commit)
            .await
            .map_err(commit_back_error)?;
        current = if old_commit.parent_ids().contains(current.id()) {
            old_commit
        } else {
            let builder = CommitRewriter::new(transaction.repo_mut(), old_commit, vec![current.id().clone()])
                .rebase()
                .await
                .map_err(commit_back_error)?;
            builder.write().await.map_err(commit_back_error)?
        };
        ensure_no_conflicts(&current, &job.execution_id)?;
        commits.push(current.id().clone());
    }

    let final_commit_id = current.id().clone();
    transaction
        .repo_mut()
        .rebase_descendants()
        .await
        .map_err(commit_back_error)?;
    transaction
        .commit("stage ordered commit-back series")
        .await
        .map_err(commit_back_error)?;
    Ok(StagedSeries {
        commits,
        final_commit_id,
    })
}

async fn import_job_commit(repo: &mut MutableRepo, job: &ValidatedJob) -> Result<(), WorkspaceError> {
    let backend = git::get_git_backend(repo.store()).map_err(commit_back_error)?;
    backend
        .import_head_commits([&job.commit_id])
        .map_err(commit_back_error)
}

fn ensure_no_conflicts(commit: &Commit, execution_id: &FlowExecutionId) -> Result<(), WorkspaceError> {
    if commit.has_conflict() {
        Err(WorkspaceError::CommitBackConflict {
            execution_id: execution_id.to_string(),
        })
    } else {
        Ok(())
    }
}

fn read_record(batch: &RecordBatch) -> Result<(String, String, RootAssemblyRecord), WorkspaceError> {
    let execution = record_column(batch, "execution_id")?;
    let flow = record_column(batch, "flow_id")?;
    let root: RootAssemblyRecord = serde_json::from_str(&record_column(batch, "root_record")?).map_err(record_error)?;
    Ok((execution, flow, root))
}

fn record_column(batch: &RecordBatch, name: &str) -> Result<String, WorkspaceError> {
    let index = batch.schema().index_of(name).map_err(record_error)?;
    let array = batch
        .column(index)
        .as_any()
        .downcast_ref::<StringArray>()
        .ok_or(WorkspaceError::CommitBackRecordInvalid)?;
    if array.is_null(0) {
        return Err(WorkspaceError::CommitBackRecordInvalid);
    }
    Ok(array.value(0).to_owned())
}

fn record_error(error: impl StdError + Send + Sync + 'static) -> WorkspaceError {
    WorkspaceError::JobRecord(Box::new(error))
}

fn commit_back_error(error: impl StdError + Send + Sync + 'static) -> WorkspaceError {
    WorkspaceError::Jj(Box::new(error))
}

fn hex_id(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(value.len() * 2);
    for byte in value.bytes() {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    encoded
}
