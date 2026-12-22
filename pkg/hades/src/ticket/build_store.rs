use std::collections::BTreeMap;
use std::path::Path;

use aves::flow::FlowId;
use aves::utils::database::connect_database;
use chrono::Utc;
use corv::DiscussSessionId;
use turso::Row;
use uuid::Uuid;

use super::build_targeting::{BuildDispatchRole, BuildOmission, RemoteBuildFinish, RemoteBuildPhase};
use super::storage_error::TicketStorageError;
use super::types::{BuildFailure, BuildGrant, BuildRun, BuildRunState, ProjectId, TicketId};
use crate::project::workspace::{prepare_build_logs, stage_build_logs};
use crate::utils::database::open_local_db;

const CLAIM_INSERT: &str = include_str!("queries/build_claim_insert.sql");
const RUN_GET: &str = include_str!("queries/build_run_get.sql");
const RUN_LIST: &str = include_str!("queries/build_run_list.sql");
const RUNNING_LIST: &str = include_str!("queries/build_runs_running.sql");
const ACTIVE_GET: &str = include_str!("queries/build_run_active_get.sql");
const ACTIVE_BY_SOURCE: &str = include_str!("queries/build_run_active_by_source.sql");
const RUN_ANSWERS: &str = include_str!("queries/build_run_answers.sql");
const REMOTE_UPDATE: &str = include_str!("queries/build_run_remote_update.sql");
const REMOTE_FINISH: &str = include_str!("queries/build_run_remote_finish.sql");
const MARK_UNKNOWN: &str = include_str!("queries/build_run_mark_unknown.sql");
const RUN_FINISH: &str = include_str!("queries/build_run_finish.sql");
const RECONCILE_ORPHANS: &str = include_str!("queries/build_run_reconcile_orphans.sql");
const GRANT_SET: &str = include_str!("queries/build_grant_set.sql");
const GRANT_CLEAR: &str = include_str!("queries/build_grant_clear.sql");
const GRANT_LIST: &str = include_str!("queries/build_grant_list.sql");

/// Wakes everyone waiting on a run each time a run becomes terminal; waiters re-read their own run.
pub(super) static RUN_FINISHED: tokio::sync::Notify = tokio::sync::Notify::const_new();

impl BuildRunState {
    fn database_key(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
        }
    }
    fn from_database(value: &str) -> Result<Self, TicketStorageError> {
        match value {
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            _ => Err(TicketStorageError::InvalidBuildRecord),
        }
    }
}

impl BuildFailure {
    fn database_key(self) -> &'static str {
        match self {
            Self::NonZeroExit => "non_zero_exit",
            Self::Signaled => "signaled",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
            Self::SpawnFailed => "spawn_failed",
            Self::RunnerFailed => "runner_failed",
            Self::UnreachableWorkspace => "unreachable_workspace",
            Self::InterruptedAtRestart => "interrupted_at_restart",
            Self::PhaseChanged => "phase_changed",
            Self::LogUnavailable => "log_unavailable",
            Self::TargetUnavailable => "target_unavailable",
            Self::TargetNotAuthorized => "target_not_authorized",
            Self::TransferFailed => "transfer_failed",
            Self::PreparationFailed => "preparation_failed",
            Self::OutcomeUnknown => "outcome_unknown",
        }
    }
    fn from_database(value: &str) -> Result<Self, TicketStorageError> {
        match value {
            "non_zero_exit" => Ok(Self::NonZeroExit),
            "signaled" => Ok(Self::Signaled),
            "timed_out" => Ok(Self::TimedOut),
            "cancelled" => Ok(Self::Cancelled),
            "spawn_failed" => Ok(Self::SpawnFailed),
            "runner_failed" => Ok(Self::RunnerFailed),
            "unreachable_workspace" => Ok(Self::UnreachableWorkspace),
            "interrupted_at_restart" => Ok(Self::InterruptedAtRestart),
            "phase_changed" => Ok(Self::PhaseChanged),
            "log_unavailable" => Ok(Self::LogUnavailable),
            "target_unavailable" => Ok(Self::TargetUnavailable),
            "target_not_authorized" => Ok(Self::TargetNotAuthorized),
            "transfer_failed" => Ok(Self::TransferFailed),
            "preparation_failed" => Ok(Self::PreparationFailed),
            "outcome_unknown" => Ok(Self::OutcomeUnknown),
            _ => Err(TicketStorageError::InvalidBuildRecord),
        }
    }
}

fn uuid(value: &str) -> Result<Uuid, TicketStorageError> {
    Uuid::parse_str(value).map_err(|_| TicketStorageError::InvalidBuildRecord)
}

fn number<T: TryFrom<i64>>(value: i64) -> Result<T, TicketStorageError> {
    T::try_from(value).map_err(|_| TicketStorageError::InvalidBuildRecord)
}

fn run_from_row(row: &Row) -> Result<BuildRun, TicketStorageError> {
    Ok(BuildRun {
        run_id: uuid(&row.get::<String>(0)?)?,
        ticket_id: row.get::<Option<String>>(1)?.map(TicketId),
        stage_number: row.get::<Option<i64>>(2)?.map(number).transpose()?,
        machine_id: row.get(3)?,
        workspace_identity: row.get(4)?,
        build_work_item_id: uuid(&row.get::<String>(5)?)?,
        build_name: row.get(6)?,
        state: BuildRunState::from_database(&row.get::<String>(7)?)?,
        exit_code: row.get::<Option<i64>>(8)?.map(number).transpose()?,
        failure_category: row
            .get::<Option<String>>(9)?
            .as_deref()
            .map(BuildFailure::from_database)
            .transpose()?,
        started_at: row.get(10)?,
        finished_at: row.get(11)?,
        source_machine_id: row.get(12)?,
        dispatch_role: row
            .get::<Option<String>>(13)?
            .map(|value| match value.as_str() {
                "owner" => Ok(BuildDispatchRole::Owner),
                "mirror" => Ok(BuildDispatchRole::Mirror),
                _ => Err(TicketStorageError::InvalidBuildRecord),
            })
            .transpose()?,
        remote_phase: row
            .get::<Option<String>>(14)?
            .map(|value| match value.as_str() {
                "staging" => Ok(RemoteBuildPhase::Staging),
                "executing" => Ok(RemoteBuildPhase::Executing),
                "uncertain" => Ok(RemoteBuildPhase::Uncertain),
                _ => Err(TicketStorageError::InvalidBuildRecord),
            })
            .transpose()?,
        log_destination: row.get(15)?,
        output_complete: row
            .get::<Option<i64>>(16)?
            .map(|value| match value {
                0 => Ok(false),
                1 => Ok(true),
                _ => Err(TicketStorageError::InvalidBuildRecord),
            })
            .transpose()?,
        omissions: row
            .get::<Option<String>>(17)?
            .map(|json| serde_json::from_str(&json))
            .transpose()?
            .unwrap_or_default(),
    })
}

/// Atomically inserts a running claim. False means a conflicting row exists.
pub(super) async fn claim(
    config_dir: &Path,
    run: &BuildRun,
    session: Option<DiscussSessionId>,
) -> Result<bool, TicketStorageError> {
    insert_claim(config_dir, run, session, &run.machine_id, None, false).await
}

/// Claim a remote run using its source identity and persisted answers.
pub(super) async fn claim_remote(
    config_dir: &Path,
    run: &BuildRun,
    session: Option<DiscussSessionId>,
    answers: &BTreeMap<String, String>,
) -> Result<bool, TicketStorageError> {
    let source = run
        .source_machine_id
        .as_deref()
        .ok_or(TicketStorageError::InvalidBuildRecord)?;
    insert_claim(config_dir, run, session, source, Some(answers), true).await
}

fn phase_key(phase: &RemoteBuildPhase) -> &'static str {
    match phase {
        RemoteBuildPhase::Staging => "staging",
        RemoteBuildPhase::Executing => "executing",
        RemoteBuildPhase::Uncertain => "uncertain",
    }
}

async fn insert_claim(
    config_dir: &Path,
    run: &BuildRun,
    session: Option<DiscussSessionId>,
    claim_machine: &str,
    answers: Option<&BTreeMap<String, String>>,
    remote: bool,
) -> Result<bool, TicketStorageError> {
    let role = if remote {
        run.dispatch_role.as_ref().map(|role| match role {
            BuildDispatchRole::Owner => "owner",
            BuildDispatchRole::Mirror => "mirror",
        })
    } else {
        None
    };
    let omissions = if remote {
        Some(serde_json::to_string(&run.omissions)?)
    } else {
        None
    };
    let answers = answers.map(serde_json::to_string).transpose()?;
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let tx = connection.transaction().await?;
    let changed = tx
        .execute(
            CLAIM_INSERT,
            turso::params![
                run.run_id.to_string(),
                run.ticket_id.as_ref().map(|id| id.0.clone()),
                run.stage_number.map(i64::from),
                run.machine_id.clone(),
                run.workspace_identity.clone(),
                run.build_work_item_id.to_string(),
                run.build_name.clone(),
                run.started_at,
                session.map(|id| id.to_string()),
                claim_machine,
                if remote { run.source_machine_id.as_deref() } else { None },
                role,
                if remote {
                    run.remote_phase.as_ref().map(phase_key)
                } else {
                    None
                },
                if remote { run.log_destination.as_deref() } else { None },
                if remote {
                    run.output_complete.map(i64::from)
                } else {
                    None
                },
                omissions,
                answers
            ],
        )
        .await?;
    tx.commit().await?;
    Ok(changed == 1)
}

/// Find a claim by its source, including an unresolved outcome.
pub(super) async fn active_by_source(
    config_dir: &Path,
    source_machine: &str,
    workspace_identity: &str,
    build_id: Uuid,
) -> Result<Option<BuildRun>, TicketStorageError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(
            ACTIVE_BY_SOURCE,
            (source_machine, workspace_identity, build_id.to_string()),
        )
        .await?;
    rows.next().await?.map(|row| run_from_row(&row)).transpose()
}

/// Read the answers persisted with a remote claim.
pub(super) async fn read_answers(
    config_dir: &Path,
    run_id: Uuid,
) -> Result<Option<BTreeMap<String, String>>, TicketStorageError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(RUN_ANSWERS, (run_id.to_string(),)).await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    row.get::<Option<String>>(0)?
        .map(|json| serde_json::from_str(&json).map_err(Into::into))
        .transpose()
}

/// Update facts learned while a remote dispatch is running.
pub(super) async fn update_remote_facts(
    config_dir: &Path,
    run_id: Uuid,
    phase: Option<RemoteBuildPhase>,
    executor_machine_id: Option<&str>,
    omissions: Option<&[BuildOmission]>,
) -> Result<(), TicketStorageError> {
    let omissions = omissions.map(serde_json::to_string).transpose()?;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    connection
        .execute(
            REMOTE_UPDATE,
            turso::params![
                run_id.to_string(),
                phase.as_ref().map(phase_key),
                executor_machine_id,
                omissions
            ],
        )
        .await?;
    Ok(())
}

/// Record a remote result, including resolution of an unknown outcome.
pub(super) async fn finish_remote(
    config_dir: &Path,
    run_id: Uuid,
    finish: &RemoteBuildFinish,
) -> Result<Option<BuildRun>, TicketStorageError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(
            REMOTE_FINISH,
            turso::params![
                run_id.to_string(),
                finish.state.database_key(),
                finish.failure.map(BuildFailure::database_key),
                finish.exit_code.map(i64::from),
                Utc::now().timestamp(),
                finish.log_destination.as_deref(),
                i64::from(finish.output_complete)
            ],
        )
        .await?;
    let result = rows
        .next()
        .await?
        .map(|row| run_from_row(&row))
        .transpose()?;
    drop(rows);
    if result.is_some() {
        RUN_FINISHED.notify_waiters();
    }
    Ok(result)
}

/// Mark a running remote outcome unknown without releasing its claim.
pub(super) async fn mark_unknown(config_dir: &Path, run_id: Uuid) -> Result<Option<BuildRun>, TicketStorageError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(MARK_UNKNOWN, (run_id.to_string(), Utc::now().timestamp()))
        .await?;
    let result = rows
        .next()
        .await?
        .map(|row| run_from_row(&row))
        .transpose()?;
    drop(rows);
    if result.is_some() {
        RUN_FINISHED.notify_waiters();
    }
    Ok(result)
}

/// One entry per active build, with a session only for attributed runs.
pub(super) async fn running(config_dir: &Path) -> Result<Vec<Option<DiscussSessionId>>, TicketStorageError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(RUNNING_LIST, ()).await?;
    let mut sessions = Vec::new();
    while let Some(row) = rows.next().await? {
        let session = row
            .get::<Option<String>>(0)?
            .map(|id| serde_json::from_value(serde_json::Value::String(id)))
            .transpose()
            .map_err(|_| TicketStorageError::InvalidBuildRecord)?;
        sessions.push(session);
    }
    Ok(sessions)
}

/// Read one run.
pub(super) async fn get(config_dir: &Path, run_id: Uuid) -> Result<Option<BuildRun>, TicketStorageError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(RUN_GET, (run_id.to_string(),)).await?;
    rows.next().await?.map(|row| run_from_row(&row)).transpose()
}

/// Find the current claim for a canonical machine, workspace and build.
pub(super) async fn active(
    config_dir: &Path,
    machine: &str,
    workspace: &str,
    build: Uuid,
) -> Result<Option<BuildRun>, TicketStorageError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(ACTIVE_GET, (machine, workspace, build.to_string()))
        .await?;
    rows.next().await?.map(|row| run_from_row(&row)).transpose()
}

/// List the 50 newest runs for a ticket.
pub(super) async fn list(config_dir: &Path, ticket: &TicketId) -> Result<Vec<BuildRun>, TicketStorageError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(RUN_LIST, (ticket.0.as_str(),)).await?;
    let mut runs = Vec::new();
    while let Some(row) = rows.next().await? {
        runs.push(run_from_row(&row)?);
    }
    Ok(runs)
}

/// Finish a running claim once; terminal states cannot be overwritten.
pub(super) async fn finish(
    config_dir: &Path,
    run_id: Uuid,
    state: BuildRunState,
    failure: Option<BuildFailure>,
    exit_code: Option<i32>,
    finished_at: i64,
) -> Result<bool, TicketStorageError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let finished = connection
        .execute(
            RUN_FINISH,
            turso::params![
                run_id.to_string(),
                state.database_key(),
                failure.map(BuildFailure::database_key),
                exit_code.map(i64::from),
                finished_at
            ],
        )
        .await?
        == 1;
    if finished {
        RUN_FINISHED.notify_waiters();
    }
    Ok(finished)
}

pub(super) struct BuildLogPaths<'a> {
    pub(super) stdout: &'a Path,
    pub(super) stderr: &'a Path,
}

/// Preserve the resolved log sources before making the run terminal.
pub(super) async fn finish_with_logs(
    config_dir: &Path,
    run_id: Uuid,
    state: BuildRunState,
    failure: Option<BuildFailure>,
    exit_code: Option<i32>,
    finished_at: i64,
    logs: BuildLogPaths<'_>,
) -> Result<bool, TicketStorageError> {
    let run = get(config_dir, run_id).await?;
    let owner = run.as_ref().and_then(|run| {
        run.ticket_id
            .as_ref()
            .map(|ticket| (ticket, run.stage_number))
    });
    if run
        .as_ref()
        .is_some_and(|run| run.state == BuildRunState::Running)
        && let Some((ticket, stage)) = owner
        && let Err(error) = prepare_build_logs(config_dir, &ticket.0, run_id, stage, logs.stdout, logs.stderr).await
    {
        tracing::warn!(%error, "Could not record pending build logs");
    }
    let finished = finish(config_dir, run_id, state, failure, exit_code, finished_at).await?;
    if finished
        && let Some((ticket, stage)) = owner
        && let Err(error) = stage_build_logs(config_dir, &ticket.0, run_id, stage, logs.stdout, logs.stderr).await
    {
        tracing::warn!(%error, "Could not preserve build logs");
    }
    Ok(finished)
}

/// Fail all running orphan runs after restart.
pub(super) async fn reconcile_orphans(config_dir: &Path, finished_at: i64) -> Result<u64, TicketStorageError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let failed = connection
        .execute(RECONCILE_ORPHANS, (finished_at,))
        .await?;
    if failed > 0 {
        RUN_FINISHED.notify_waiters();
    }
    Ok(failed)
}

/// Set a phase grant idempotently.
pub(super) async fn grant_set(config_dir: &Path, grant: &BuildGrant) -> Result<(), TicketStorageError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    connection
        .execute(
            GRANT_SET,
            turso::params![
                grant.project_id.0.clone(),
                grant.set_work_item_id.to_string(),
                grant.phase_flow_id.to_string(),
                grant.build_work_item_id.to_string(),
                grant.created_at
            ],
        )
        .await?;
    Ok(())
}

/// Clear one phase grant.
pub(super) async fn grant_clear(config_dir: &Path, grant: &BuildGrant) -> Result<(), TicketStorageError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    connection
        .execute(
            GRANT_CLEAR,
            turso::params![
                grant.project_id.0.clone(),
                grant.set_work_item_id.to_string(),
                grant.phase_flow_id.to_string(),
                grant.build_work_item_id.to_string()
            ],
        )
        .await?;
    Ok(())
}

/// Read all grants for a project.
pub(super) async fn grant_list(config_dir: &Path, project: &ProjectId) -> Result<Vec<BuildGrant>, TicketStorageError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(GRANT_LIST, (project.0.as_str(),)).await?;
    let mut grants = Vec::new();
    while let Some(row) = rows.next().await? {
        grants.push(BuildGrant {
            project_id: ProjectId(row.get(0)?),
            set_work_item_id: uuid(&row.get::<String>(1)?)?,
            phase_flow_id: FlowId(uuid(&row.get::<String>(2)?)?),
            build_work_item_id: uuid(&row.get::<String>(3)?)?,
            created_at: row.get(4)?,
        });
    }
    Ok(grants)
}
