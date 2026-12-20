use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::project::ProjectError;
use crate::ticket::{BuildFailure, BuildOutputLengths, BuildRunState};
use crate::utils::database::open_local_db;

use super::admission::{AdmissionHandoff, AdmissionRecord, AdmissionState, BuildRequester, RemoteDelegation};

const CREATE: &str = include_str!("queries/journal_create.sql");
const ADVANCE: &str = include_str!("queries/journal_advance.sql");
const CANCEL_INTENT: &str = include_str!("queries/journal_cancel_intent.sql");
const READ: &str = include_str!("queries/journal_read.sql");
const FREEZE: &str = include_str!("queries/journal_freeze.sql");
const RELEASE: &str = include_str!("queries/journal_release_resources.sql");
const SET_RESOURCES: &str = include_str!("queries/journal_set_resources.sql");
const SET_ADMISSION: &str = include_str!("queries/journal_set_admission_state.sql");
const SET_HANDOFF: &str = include_str!("queries/journal_set_handoff.sql");
const APPEND_LEDGER: &str = include_str!("queries/ledger_append.sql");
const LIST_NONTERMINAL: &str = include_str!("queries/journal_list_nonterminal.sql");
const LIST_STALE: &str = include_str!("queries/journal_list_stale.sql");
const LIST_UNRELEASED: &str = include_str!("queries/journal_list_unreleased.sql");
const LIST_PRESTART_RESOURCES: &str = include_str!("queries/journal_list_prestart_resources.sql");
const LIST_FINISHED_OWNERS: &str = include_str!("queries/journal_list_finished_owners.sql");
const LIST_ORPHAN_RUNS: &str = include_str!("queries/journal_list_orphan_runs.sql");
const ABANDON_MISSING: &str = include_str!("queries/journal_abandon_missing.sql");

/// A durable identity and its independently releasable resources.
pub(super) struct JournalRow {
    pub(super) record: AdmissionRecord,
    pub(super) state: RemoteBuildState,
    pub(super) admission_state: Option<AdmissionState>,
    pub(super) handoff: Option<AdmissionHandoff>,
    pub(super) staged_length: u64,
    pub(super) staged_digest: Option<String>,
    pub(super) resource_path: Option<PathBuf>,
    pub(super) outcome: Option<RemoteOutcome>,
    pub(super) cause: Option<BuildFailure>,
    pub(super) progress_at: i64,
    role: RemoteRole,
    identity_frozen: bool,
    start_sent_at: Option<i64>,
}

/// Durable remote build journal operations.
pub(super) struct Journal;

fn now() -> Result<i64, ProjectError> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ProjectError::RemoteBuildInvalid)?
        .as_secs();
    i64::try_from(seconds).map_err(|_| ProjectError::RemoteBuildInvalid)
}

fn role_name(role: RemoteRole) -> &'static str {
    match role {
        RemoteRole::Authority => "authority",
        RemoteRole::Owner => "owner",
        RemoteRole::Executor => "executor",
        RemoteRole::Mirror => "mirror",
    }
}

fn state_name(state: RemoteBuildState) -> &'static str {
    match state {
        RemoteBuildState::Claimed => "claimed",
        RemoteBuildState::Staging => "staging",
        RemoteBuildState::Prepared => "prepared",
        RemoteBuildState::StartSent => "start_sent",
        RemoteBuildState::StartAttempted => "start_attempted",
        RemoteBuildState::Executing => "executing",
        RemoteBuildState::Finished => "finished",
        RemoteBuildState::Refused => "refused",
        RemoteBuildState::Unconfirmed => "unconfirmed",
        RemoteBuildState::FailedBeforeStart => "failed_before_start",
        RemoteBuildState::Abandoned => "abandoned",
        RemoteBuildState::ClosedBeforeStart => "closed_before_start",
        RemoteBuildState::Uncertain => "uncertain",
    }
}

fn parse_state(value: &str) -> Result<RemoteBuildState, ProjectError> {
    const STATES: [RemoteBuildState; 12] = [
        RemoteBuildState::Claimed,
        RemoteBuildState::Staging,
        RemoteBuildState::Prepared,
        RemoteBuildState::StartSent,
        RemoteBuildState::StartAttempted,
        RemoteBuildState::Executing,
        RemoteBuildState::Finished,
        RemoteBuildState::Refused,
        RemoteBuildState::Unconfirmed,
        RemoteBuildState::FailedBeforeStart,
        RemoteBuildState::Abandoned,
        RemoteBuildState::ClosedBeforeStart,
    ];
    STATES
        .into_iter()
        .chain([RemoteBuildState::Uncertain])
        .find(|state| state_name(*state) == value)
        .ok_or(ProjectError::RemoteBuildInvalid)
}

fn changed(count: u64) -> Result<(), ProjectError> {
    if count == 1 {
        Ok(())
    } else {
        Err(ProjectError::RemoteBuildInvalid)
    }
}

/// The local machine's role in a remote build.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RemoteRole {
    Authority,
    Owner,
    Executor,
    Mirror,
}

/// Durable progress and terminal states of a remote build.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RemoteBuildState {
    Claimed,
    Staging,
    Prepared,
    StartSent,
    StartAttempted,
    Executing,
    Finished,
    Refused,
    Unconfirmed,
    FailedBeforeStart,
    Abandoned,
    ClosedBeforeStart,
    Uncertain,
}

/// A remote execution's terminal result and output extents.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOutcome {
    pub state: BuildRunState,
    pub exit_code: Option<i32>,
    pub failure: Option<BuildFailure>,
    pub lengths: BuildOutputLengths,
}

/// A remote build lifecycle observation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RemoteReportNotice {
    Started,
    Finished {
        outcome: RemoteOutcome,
    },
    CancelRequested,
    PreStartFailure {
        state: RemoteBuildState,
        #[serde(default)]
        cause: Option<BuildFailure>,
    },
}

/// Result of a remote cancellation request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CancelAnswer {
    AbandonedBeforeStart,
    CancellationRequested,
    AlreadyFinished { outcome: RemoteOutcome },
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use aves::utils::database::connect_database;
    use uuid::Uuid;

    use super::{
        AdmissionRecord, AdmissionState, BuildFailure, BuildOutputLengths, BuildRequester, BuildRunState, Journal,
        RemoteBuildState as State, RemoteOutcome, RemoteRole as Role, eligible_prestart_proof,
    };
    use crate::utils::database::open_local_db;
    use crate::utils::migrations::apply_all_migrations;

    fn record() -> AdmissionRecord {
        AdmissionRecord {
            run_id: Uuid::new_v4(),
            ticket_id: None,
            stage_number: None,
            build_id: Uuid::new_v4(),
            build_name: "build".into(),
            steps: Vec::new(),
            answers: BTreeMap::new(),
            requester: BuildRequester::User,
            authority: "authority".into(),
            source_machine: "source".into(),
            workspace_identity: "workspace".into(),
            target_machine: "target".into(),
            delegation: None,
        }
    }

    async fn advance(path: &Path, id: Uuid, role: Role, from: State, to: State) -> bool {
        Journal::advance(path, id, role, from, to).await.unwrap()
    }

    #[tokio::test]
    async fn start_attempt_and_abandon_are_mutually_exclusive() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let first = record();
        assert!(
            Journal::create(dir.path(), Role::Executor, &first)
                .await
                .unwrap()
        );
        assert!(
            advance(
                dir.path(),
                first.run_id,
                Role::Executor,
                State::Staging,
                State::Prepared
            )
            .await
        );
        assert!(
            advance(
                dir.path(),
                first.run_id,
                Role::Executor,
                State::Prepared,
                State::StartAttempted
            )
            .await
        );
        assert!(
            !advance(
                dir.path(),
                first.run_id,
                Role::Executor,
                State::Prepared,
                State::StartAttempted
            )
            .await
        );
        assert!(
            !advance(
                dir.path(),
                first.run_id,
                Role::Executor,
                State::Prepared,
                State::Abandoned
            )
            .await
        );
        assert!(
            !advance(
                dir.path(),
                first.run_id,
                Role::Executor,
                State::StartAttempted,
                State::Abandoned
            )
            .await
        );

        let second = record();
        assert!(
            Journal::create(dir.path(), Role::Executor, &second)
                .await
                .unwrap()
        );
        assert!(
            advance(
                dir.path(),
                second.run_id,
                Role::Executor,
                State::Staging,
                State::Prepared
            )
            .await
        );
        assert!(
            advance(
                dir.path(),
                second.run_id,
                Role::Executor,
                State::Prepared,
                State::Abandoned
            )
            .await
        );
        assert!(
            !advance(
                dir.path(),
                second.run_id,
                Role::Executor,
                State::Prepared,
                State::StartAttempted
            )
            .await
        );
        assert!(
            !Journal::create(dir.path(), Role::Executor, &second)
                .await
                .unwrap()
        );
        let row = Journal::read(dir.path(), second.run_id, Role::Executor)
            .await
            .unwrap()
            .unwrap();
        assert!(eligible_prestart_proof(&row, Role::Executor));
        assert!(!eligible_prestart_proof(&row, Role::Owner));
    }

    #[tokio::test]
    async fn missing_executor_abandon_reserves_a_frozen_identity() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let record = record();
        assert!(
            Journal::abandon_missing(dir.path(), record.run_id, "source", "target")
                .await
                .unwrap()
        );
        assert!(
            !Journal::abandon_missing(dir.path(), record.run_id, "source", "target")
                .await
                .unwrap()
        );
        assert!(
            !Journal::create(dir.path(), Role::Executor, &record)
                .await
                .unwrap()
        );
        let row = Journal::read(dir.path(), record.run_id, Role::Executor)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.state, State::Abandoned);
        assert_eq!(row.record.source_machine, "source");
        assert!(eligible_prestart_proof(&row, Role::Executor));
        assert_ne!(row.record, record);
    }

    #[tokio::test]
    async fn closed_owner_never_sends_start_and_uncertain_remains_recoverable() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let closed = record();
        Journal::create(dir.path(), Role::Owner, &closed)
            .await
            .unwrap();
        assert!(
            advance(
                dir.path(),
                closed.run_id,
                Role::Owner,
                State::Claimed,
                State::ClosedBeforeStart
            )
            .await
        );
        assert!(
            !advance(
                dir.path(),
                closed.run_id,
                Role::Owner,
                State::Prepared,
                State::StartSent
            )
            .await
        );
        let row = Journal::read(dir.path(), closed.run_id, Role::Owner)
            .await
            .unwrap()
            .unwrap();
        assert!(eligible_prestart_proof(&row, Role::Owner));
        assert!(!eligible_prestart_proof(&row, Role::Executor));

        let uncertain = record();
        Journal::create(dir.path(), Role::Owner, &uncertain)
            .await
            .unwrap();
        assert!(
            advance(
                dir.path(),
                uncertain.run_id,
                Role::Owner,
                State::Claimed,
                State::Staging
            )
            .await
        );
        assert!(
            advance(
                dir.path(),
                uncertain.run_id,
                Role::Owner,
                State::Staging,
                State::Prepared
            )
            .await
        );
        assert!(
            advance(
                dir.path(),
                uncertain.run_id,
                Role::Owner,
                State::Prepared,
                State::StartSent
            )
            .await
        );
        assert!(
            advance(
                dir.path(),
                uncertain.run_id,
                Role::Owner,
                State::StartSent,
                State::Uncertain
            )
            .await
        );
        let row = Journal::read(dir.path(), uncertain.run_id, Role::Owner)
            .await
            .unwrap()
            .unwrap();
        assert!(!eligible_prestart_proof(&row, Role::Owner));
        assert_eq!(
            Journal::list_nonterminal(dir.path(), Role::Owner)
                .await
                .unwrap(),
            vec![uncertain.run_id]
        );
        assert!(
            !advance(
                dir.path(),
                uncertain.run_id,
                Role::Owner,
                State::Uncertain,
                State::ClosedBeforeStart
            )
            .await
        );
    }

    #[tokio::test]
    async fn admission_withdrawal_is_durable_and_irreversible() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let record = record();
        Journal::create(dir.path(), Role::Authority, &record)
            .await
            .unwrap();
        Journal::set_admission_state(dir.path(), record.run_id, AdmissionState::Withdrawn)
            .await
            .unwrap();
        let row = Journal::read(dir.path(), record.run_id, Role::Authority)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.admission_state, Some(AdmissionState::Withdrawn));
        assert!(
            Journal::set_admission_state(dir.path(), record.run_id, AdmissionState::Admitted)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn orphan_scan_requires_preboot_run_without_any_journal_role() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        let old = record();
        let current = record();
        let journaled = record();
        for (run, started) in [(&old, 9_i64), (&current, 10), (&journaled, 9)] {
            connection.execute(
                "INSERT INTO ticket_build_runs (run_id, machine_id, workspace_identity, build_work_item_id, build_name, state, started_at, dispatch_role) VALUES (?1, ?2, ?3, ?4, ?5, 'running', ?6, 'mirror')",
                turso::params![run.run_id.to_string(), run.target_machine.clone(), run.run_id.to_string(), run.build_id.to_string(), run.build_name.clone(), started],
            ).await.unwrap();
        }
        Journal::create(dir.path(), Role::Authority, &journaled)
            .await
            .unwrap();
        assert_eq!(
            Journal::list_orphan_runs(dir.path(), 10).await.unwrap(),
            vec![old.run_id]
        );
    }

    #[tokio::test]
    async fn only_frozen_executor_prestart_terminals_are_proofs() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        for state in [State::Refused, State::Unconfirmed, State::Abandoned] {
            let record = record();
            Journal::create(dir.path(), Role::Executor, &record)
                .await
                .unwrap();
            let before = Journal::read(dir.path(), record.run_id, Role::Executor)
                .await
                .unwrap()
                .unwrap();
            assert!(!eligible_prestart_proof(&before, Role::Executor));
            assert!(advance(dir.path(), record.run_id, Role::Executor, State::Staging, state).await);
            let after = Journal::read(dir.path(), record.run_id, Role::Executor)
                .await
                .unwrap()
                .unwrap();
            assert!(eligible_prestart_proof(&after, Role::Executor));
            assert!(!eligible_prestart_proof(&after, Role::Mirror));
        }
        let attempted = record();
        Journal::create(dir.path(), Role::Executor, &attempted)
            .await
            .unwrap();
        assert!(
            advance(
                dir.path(),
                attempted.run_id,
                Role::Executor,
                State::Staging,
                State::Prepared
            )
            .await
        );
        assert!(
            advance(
                dir.path(),
                attempted.run_id,
                Role::Executor,
                State::Prepared,
                State::StartAttempted
            )
            .await
        );
        assert!(
            advance(
                dir.path(),
                attempted.run_id,
                Role::Executor,
                State::StartAttempted,
                State::FailedBeforeStart
            )
            .await
        );
        let after = Journal::read(dir.path(), attempted.run_id, Role::Executor)
            .await
            .unwrap()
            .unwrap();
        assert!(eligible_prestart_proof(&after, Role::Executor));
    }

    #[tokio::test]
    async fn cancel_intent_wins_only_if_written_before_prestart_freeze() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let cancelled = record();
        let failed = record();
        for entry in [&cancelled, &failed] {
            Journal::create(dir.path(), Role::Owner, entry)
                .await
                .unwrap();
            for (from, to) in [
                (State::Claimed, State::Staging),
                (State::Staging, State::Prepared),
                (State::Prepared, State::StartSent),
                (State::StartSent, State::Uncertain),
            ] {
                assert!(advance(dir.path(), entry.run_id, Role::Owner, from, to).await);
            }
        }
        let outcome = RemoteOutcome {
            state: BuildRunState::Failed,
            exit_code: None,
            failure: Some(BuildFailure::PreparationFailed),
            lengths: BuildOutputLengths { stdout: 0, stderr: 0 },
        };
        Journal::cancel_intent(dir.path(), cancelled.run_id)
            .await
            .unwrap();
        Journal::freeze_prestart(dir.path(), cancelled.run_id, &outcome)
            .await
            .unwrap();
        Journal::freeze_prestart(dir.path(), failed.run_id, &outcome)
            .await
            .unwrap();
        assert!(
            Journal::cancel_intent(dir.path(), failed.run_id)
                .await
                .is_err()
        );
        let first = Journal::read(dir.path(), cancelled.run_id, Role::Owner)
            .await
            .unwrap()
            .unwrap();
        let second = Journal::read(dir.path(), failed.run_id, Role::Owner)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first.outcome.unwrap().failure, Some(BuildFailure::Cancelled));
        assert_eq!(second.outcome.unwrap().failure, Some(BuildFailure::PreparationFailed));
    }

    #[tokio::test]
    async fn frozen_identity_survives_resource_release() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let record = record();
        Journal::create(dir.path(), Role::Executor, &record)
            .await
            .unwrap();
        Journal::set_resources(
            dir.path(),
            record.run_id,
            Role::Executor,
            Some(Path::new("staged")),
            12,
            Some("digest"),
        )
        .await
        .unwrap();
        assert!(
            advance(
                dir.path(),
                record.run_id,
                Role::Executor,
                State::Staging,
                State::Prepared
            )
            .await
        );
        assert!(
            advance(
                dir.path(),
                record.run_id,
                Role::Executor,
                State::Prepared,
                State::StartAttempted
            )
            .await
        );
        assert!(
            advance(
                dir.path(),
                record.run_id,
                Role::Executor,
                State::StartAttempted,
                State::Executing
            )
            .await
        );
        let outcome = RemoteOutcome {
            state: BuildRunState::Failed,
            exit_code: Some(1),
            failure: Some(BuildFailure::NonZeroExit),
            lengths: BuildOutputLengths { stdout: 7, stderr: 9 },
        };
        Journal::freeze(dir.path(), record.run_id, Role::Executor, &outcome)
            .await
            .unwrap();
        Journal::set_resources(dir.path(), record.run_id, Role::Executor, None, 0, None)
            .await
            .unwrap();
        let row = Journal::read(dir.path(), record.run_id, Role::Executor)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.record, record);
        assert_eq!(row.state, State::Finished);
        assert_eq!(row.outcome, Some(outcome));
        assert_eq!(row.resource_path, None);
        assert_eq!(row.staged_length, 0);
        assert!(!eligible_prestart_proof(&row, Role::Executor));
        assert!(
            !Journal::create(dir.path(), Role::Executor, &record)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn ledger_appends_without_replacing_earlier_facts() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let record = record();
        Journal::create(dir.path(), Role::Executor, &record)
            .await
            .unwrap();
        Journal::append_ledger(dir.path(), record.run_id, Role::Executor, "first", "one")
            .await
            .unwrap();
        Journal::append_ledger(dir.path(), record.run_id, Role::Executor, "second", "two")
            .await
            .unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        let mut rows = connection
            .query(
                "SELECT seq, fact, detail FROM remote_build_ledger WHERE run_id = ?1 ORDER BY seq",
                (record.run_id.to_string(),),
            )
            .await
            .unwrap();
        let first = rows.next().await.unwrap().unwrap();
        assert_eq!(
            (
                first.get::<i64>(0).unwrap(),
                first.get::<String>(1).unwrap(),
                first.get::<String>(2).unwrap()
            ),
            (1, "first".into(), "one".into())
        );
        let second = rows.next().await.unwrap().unwrap();
        assert_eq!(
            (
                second.get::<i64>(0).unwrap(),
                second.get::<String>(1).unwrap(),
                second.get::<String>(2).unwrap()
            ),
            (2, "second".into(), "two".into())
        );
        assert!(rows.next().await.unwrap().is_none());
    }
}

impl Journal {
    /// Atomically reserve an absent executor identity with a frozen no-start proof.
    pub(super) async fn abandon_missing(
        config_dir: &Path,
        run_id: Uuid,
        source: &str,
        target: &str,
    ) -> Result<bool, ProjectError> {
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        Ok(connection
            .execute(
                ABANDON_MISSING,
                (run_id.to_string(), Uuid::nil().to_string(), source, target, now()?),
            )
            .await?
            == 1)
    }
    pub(super) async fn list_orphan_runs(config_dir: &Path, boot: i64) -> Result<Vec<Uuid>, ProjectError> {
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        let mut rows = connection.query(LIST_ORPHAN_RUNS, (boot,)).await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ids.push(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::RemoteBuildInvalid)?);
        }
        Ok(ids)
    }
    pub(super) async fn list_finished_owners(config_dir: &Path) -> Result<Vec<Uuid>, ProjectError> {
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        let mut rows = connection.query(LIST_FINISHED_OWNERS, ()).await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ids.push(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::RemoteBuildInvalid)?);
        }
        Ok(ids)
    }

    pub(super) async fn list_prestart_resources(config_dir: &Path) -> Result<Vec<Uuid>, ProjectError> {
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        let mut rows = connection.query(LIST_PRESTART_RESOURCES, ()).await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ids.push(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::RemoteBuildInvalid)?);
        }
        Ok(ids)
    }
    pub(super) async fn set_resources(
        config_dir: &Path,
        run_id: Uuid,
        role: RemoteRole,
        path: Option<&Path>,
        staged_length: u64,
        staged_digest: Option<&str>,
    ) -> Result<(), ProjectError> {
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        let timestamp = now()?;
        if path.is_none()
            && staged_length == 0
            && staged_digest.is_none()
            && connection
                .execute(RELEASE, (run_id.to_string(), role_name(role), timestamp))
                .await?
                == 1
        {
            return Ok(());
        }
        let path = path
            .map(|p| p.to_str().ok_or(ProjectError::RemoteBuildInvalid))
            .transpose()?;
        let length = i64::try_from(staged_length).map_err(|_| ProjectError::RemoteBuildInvalid)?;
        changed(
            connection
                .execute(
                    SET_RESOURCES,
                    turso::params![
                        run_id.to_string(),
                        role_name(role),
                        path,
                        length,
                        staged_digest,
                        timestamp
                    ],
                )
                .await?,
        )
    }

    pub(super) async fn set_admission_state(
        config_dir: &Path,
        run_id: Uuid,
        state: AdmissionState,
    ) -> Result<(), ProjectError> {
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        let value = match state {
            AdmissionState::Admitted => "admitted",
            AdmissionState::Withdrawn => "withdrawn",
        };
        changed(
            connection
                .execute(SET_ADMISSION, (run_id.to_string(), value, now()?))
                .await?,
        )
    }

    pub(super) async fn set_handoff(
        config_dir: &Path,
        run_id: Uuid,
        handoff: AdmissionHandoff,
    ) -> Result<(), ProjectError> {
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        let value = match handoff {
            AdmissionHandoff::NotWritten => "none",
            AdmissionHandoff::Pending => "written",
            AdmissionHandoff::Delivered => "delivered",
        };
        changed(
            connection
                .execute(SET_HANDOFF, (run_id.to_string(), value, now()?))
                .await?,
        )
    }

    pub(super) async fn append_ledger(
        config_dir: &Path,
        run_id: Uuid,
        role: RemoteRole,
        fact: &str,
        detail: &str,
    ) -> Result<(), ProjectError> {
        if role != RemoteRole::Executor {
            return Err(ProjectError::RemoteBuildInvalid);
        }
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        changed(
            connection
                .execute(
                    APPEND_LEDGER,
                    (run_id.to_string(), role_name(role), fact, detail, now()?),
                )
                .await?,
        )
    }

    pub(super) async fn list_nonterminal(config_dir: &Path, role: RemoteRole) -> Result<Vec<Uuid>, ProjectError> {
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        let mut rows = connection
            .query(LIST_NONTERMINAL, (role_name(role),))
            .await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ids.push(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::RemoteBuildInvalid)?);
        }
        Ok(ids)
    }

    pub(super) async fn list_stale_staging(config_dir: &Path, older_than: i64) -> Result<Vec<Uuid>, ProjectError> {
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        let mut rows = connection.query(LIST_STALE, (older_than,)).await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ids.push(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::RemoteBuildInvalid)?);
        }
        Ok(ids)
    }

    pub(super) async fn list_unreleased_finished(
        config_dir: &Path,
        older_than: i64,
    ) -> Result<Vec<Uuid>, ProjectError> {
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        let mut rows = connection.query(LIST_UNRELEASED, (older_than,)).await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ids.push(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::RemoteBuildInvalid)?);
        }
        Ok(ids)
    }
}

/// Only durable local pre-start facts establish that execution never began.
pub(super) fn eligible_prestart_proof(row: &JournalRow, role: RemoteRole) -> bool {
    row.role == role
        && match role {
            RemoteRole::Owner => row.state == RemoteBuildState::ClosedBeforeStart && row.start_sent_at.is_none(),
            RemoteRole::Executor => {
                row.identity_frozen
                    && matches!(
                        row.state,
                        RemoteBuildState::Refused
                            | RemoteBuildState::Unconfirmed
                            | RemoteBuildState::FailedBeforeStart
                            | RemoteBuildState::Abandoned
                    )
            }
            RemoteRole::Authority | RemoteRole::Mirror => false,
        }
}

impl Journal {
    pub(super) async fn read(
        config_dir: &Path,
        run_id: Uuid,
        role: RemoteRole,
    ) -> Result<Option<JournalRow>, ProjectError> {
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        let mut rows = connection
            .query(READ, (run_id.to_string(), role_name(role)))
            .await?;
        let Some(row) = rows.next().await? else {
            return Ok(None);
        };
        let requester = match row.get::<String>(9)?.as_str() {
            "user" => BuildRequester::User,
            "session" => BuildRequester::Session {
                session_id: serde_json::from_str(
                    &row.get::<Option<String>>(10)?
                        .ok_or(ProjectError::RemoteBuildInvalid)?,
                )?,
            },
            _ => return Err(ProjectError::RemoteBuildInvalid),
        };
        let delegation = match (row.get::<Option<String>>(15)?, row.get::<Option<String>>(16)?) {
            (None, None) => None,
            (Some(id), Some(execution)) => Some(RemoteDelegation {
                delegation_id: Uuid::parse_str(&id).map_err(|_| ProjectError::RemoteBuildInvalid)?,
                execution_id: serde_json::from_str(&execution)?,
            }),
            _ => return Err(ProjectError::RemoteBuildInvalid),
        };
        let admission_state = match row.get::<Option<String>>(17)?.as_deref() {
            None => None,
            Some("admitted") => Some(AdmissionState::Admitted),
            Some("withdrawn") => Some(AdmissionState::Withdrawn),
            _ => return Err(ProjectError::RemoteBuildInvalid),
        };
        let handoff = match row.get::<Option<String>>(18)?.as_deref() {
            None => None,
            Some("none") => Some(AdmissionHandoff::NotWritten),
            Some("written") => Some(AdmissionHandoff::Pending),
            Some("delivered") => Some(AdmissionHandoff::Delivered),
            _ => return Err(ProjectError::RemoteBuildInvalid),
        };
        let terminal: Option<String> = row.get(23)?;
        let outcome = if let Some(terminal) = terminal {
            let exit = row
                .get::<Option<i64>>(24)?
                .map(i32::try_from)
                .transpose()
                .map_err(|_| ProjectError::RemoteBuildInvalid)?;
            let failure = row
                .get::<Option<String>>(25)?
                .map(|s| serde_json::from_str(&s))
                .transpose()?;
            let stdout = row
                .get::<Option<i64>>(26)?
                .ok_or(ProjectError::RemoteBuildInvalid)?;
            let stderr = row
                .get::<Option<i64>>(27)?
                .ok_or(ProjectError::RemoteBuildInvalid)?;
            Some(RemoteOutcome {
                state: serde_json::from_str(&terminal)?,
                exit_code: exit,
                failure,
                lengths: BuildOutputLengths {
                    stdout: u64::try_from(stdout).map_err(|_| ProjectError::RemoteBuildInvalid)?,
                    stderr: u64::try_from(stderr).map_err(|_| ProjectError::RemoteBuildInvalid)?,
                },
            })
        } else {
            None
        };
        Ok(Some(JournalRow {
            record: AdmissionRecord {
                run_id,
                ticket_id: row.get::<Option<String>>(3)?.map(crate::ticket::TicketId),
                stage_number: row
                    .get::<Option<i64>>(4)?
                    .map(u32::try_from)
                    .transpose()
                    .map_err(|_| ProjectError::RemoteBuildInvalid)?,
                build_id: Uuid::parse_str(&row.get::<String>(5)?).map_err(|_| ProjectError::RemoteBuildInvalid)?,
                build_name: row.get(6)?,
                steps: serde_json::from_str(&row.get::<String>(7)?)?,
                answers: serde_json::from_str(&row.get::<String>(8)?)?,
                requester,
                source_machine: row.get(11)?,
                workspace_identity: row.get(12)?,
                target_machine: row.get(13)?,
                authority: row.get(14)?,
                delegation,
            },
            state: parse_state(&row.get::<String>(2)?)?,
            admission_state,
            handoff,
            staged_length: u64::try_from(row.get::<i64>(19)?).map_err(|_| ProjectError::RemoteBuildInvalid)?,
            staged_digest: row.get(20)?,
            resource_path: row.get::<Option<String>>(21)?.map(PathBuf::from),
            start_sent_at: row.get(22)?,
            outcome,
            cause: row
                .get::<Option<String>>(25)?
                .map(|s| serde_json::from_str(&s))
                .transpose()?,
            identity_frozen: row.get::<i64>(28)? == 1,
            progress_at: row.get(31)?,
            role,
        }))
    }

    pub(super) async fn create(
        config_dir: &Path,
        role: RemoteRole,
        record: &AdmissionRecord,
    ) -> Result<bool, ProjectError> {
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        let (requester, session) = match &record.requester {
            BuildRequester::User => ("user", None),
            BuildRequester::Session { session_id } => ("session", Some(serde_json::to_string(session_id)?)),
        };
        let delegation = record
            .delegation
            .as_ref()
            .map(|d| d.delegation_id.to_string());
        let execution = record
            .delegation
            .as_ref()
            .map(|d| serde_json::to_string(&d.execution_id))
            .transpose()?;
        let initial = if role == RemoteRole::Executor {
            RemoteBuildState::Staging
        } else {
            RemoteBuildState::Claimed
        };
        let admission = (role == RemoteRole::Authority).then_some("admitted");
        let handoff = (role == RemoteRole::Authority).then_some("none");
        Ok(connection
            .execute(
                CREATE,
                turso::params![
                    record.run_id.to_string(),
                    role_name(role),
                    state_name(initial),
                    record.ticket_id.as_ref().map(|id| id.0.clone()),
                    record.stage_number.map(i64::from),
                    record.build_id.to_string(),
                    record.build_name.clone(),
                    serde_json::to_string(&record.steps)?,
                    serde_json::to_string(&record.answers)?,
                    requester,
                    session,
                    record.source_machine.clone(),
                    record.workspace_identity.clone(),
                    record.target_machine.clone(),
                    record.authority.clone(),
                    delegation,
                    execution,
                    admission,
                    handoff,
                    now()?
                ],
            )
            .await?
            == 1)
    }

    pub(super) async fn advance(
        config_dir: &Path,
        run_id: Uuid,
        role: RemoteRole,
        from: RemoteBuildState,
        to: RemoteBuildState,
    ) -> Result<bool, ProjectError> {
        Self::advance_with_cause(config_dir, run_id, role, from, to, None).await
    }

    pub(super) async fn cancel_intent(config_dir: &Path, run_id: Uuid) -> Result<(), ProjectError> {
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        changed(
            connection
                .execute(CANCEL_INTENT, (run_id.to_string(),))
                .await?,
        )
    }

    pub(super) async fn advance_with_cause(
        config_dir: &Path,
        run_id: Uuid,
        role: RemoteRole,
        from: RemoteBuildState,
        to: RemoteBuildState,
        cause: Option<BuildFailure>,
    ) -> Result<bool, ProjectError> {
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        Ok(connection
            .execute(
                ADVANCE,
                (
                    run_id.to_string(),
                    role_name(role),
                    state_name(from),
                    state_name(to),
                    now()?,
                    cause.as_ref().map(serde_json::to_string).transpose()?,
                ),
            )
            .await?
            == 1)
    }

    pub(super) async fn freeze(
        config_dir: &Path,
        run_id: Uuid,
        role: RemoteRole,
        outcome: &RemoteOutcome,
    ) -> Result<(), ProjectError> {
        Self::freeze_inner(config_dir, run_id, role, outcome, false).await
    }

    pub(super) async fn freeze_prestart(
        config_dir: &Path,
        run_id: Uuid,
        outcome: &RemoteOutcome,
    ) -> Result<(), ProjectError> {
        Self::freeze_inner(config_dir, run_id, RemoteRole::Owner, outcome, true).await
    }

    async fn freeze_inner(
        config_dir: &Path,
        run_id: Uuid,
        role: RemoteRole,
        outcome: &RemoteOutcome,
        prestart: bool,
    ) -> Result<(), ProjectError> {
        if outcome.state == BuildRunState::Running || outcome.failure == Some(BuildFailure::OutcomeUnknown) {
            return Err(ProjectError::RemoteBuildInvalid);
        }
        let db = open_local_db(config_dir).await?;
        let connection = connect_database(&db).await?;
        let failure = outcome
            .failure
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let stdout = i64::try_from(outcome.lengths.stdout).map_err(|_| ProjectError::RemoteBuildInvalid)?;
        let stderr = i64::try_from(outcome.lengths.stderr).map_err(|_| ProjectError::RemoteBuildInvalid)?;
        let count = connection
            .execute(
                FREEZE,
                turso::params![
                    run_id.to_string(),
                    role_name(role),
                    "finished",
                    serde_json::to_string(&outcome.state)?,
                    outcome.exit_code.map(i64::from),
                    failure,
                    stdout,
                    stderr,
                    now()?,
                    i64::from(prestart)
                ],
            )
            .await?;
        if count == 1 {
            return Ok(());
        }
        let existing = Self::read(config_dir, run_id, role).await?;
        if existing.is_some_and(|row| {
            row.identity_frozen
                && row.state == RemoteBuildState::Finished
                && (row.outcome.as_ref() == Some(outcome) || (prestart && row.cause == Some(BuildFailure::Cancelled)))
        }) {
            Ok(())
        } else {
            Err(ProjectError::RemoteBuildInvalid)
        }
    }
}
