//! Ticket-owned data purge.

use std::path::{Component, Path, PathBuf};

use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use cap_fs_ext::DirExt;
use cap_std::{ambient_authority, fs::Dir};
use corv::{DiscussSessionId, RemoveSessionInput, dispatch_remove_session};
use turso::transaction::TransactionBehavior;

use crate::documents::purge_ticket_workbook;
use crate::project::workspace::preserved::purge::build_log_paths;
use crate::project::{ProjectSudoService, PurgePreservedSourceInput};
use crate::reviews::purge_ticket_reviews;
use crate::tasks::purge_ticket_tasks;
use crate::ticket::{TicketError, TicketId};
use crate::utils::database::open_local_db;

use super::{index, reader};

const CAPTURE_SESSIONS: &str = include_str!("../queries/archive_capture_sessions.sql");
const PENDING_SESSIONS: &str = include_str!("../queries/archive_pending_sessions.sql");
const SESSION_CANCELLED: &str = include_str!("../queries/archive_session_cancelled.sql");
const SESSIONS_STOPPED: &str = include_str!("../queries/archive_sessions_stopped.sql");
const PURGE_VALUES: &str = include_str!("../queries/archive_purge_values.sql");
const PURGE_SHAPES: &str = include_str!("../queries/archive_purge_shapes.sql");
const PURGE_BOOKKEEPING: &str = include_str!("../queries/archive_purge_bookkeeping.sql");
const PURGE_BUILDS: &str = include_str!("../queries/archive_purge_builds.sql");

tokio::task_local! {
    static VERIFIED_ATTEMPT: (String, String, index::ArchiveIndex);
}

/// Verify the artifact on a blocking worker once before an attempt can delete anything.
pub(super) async fn verify_attempt(
    root: &Path,
    ticket: &TicketId,
    project: &str,
    stored: &index::ArchiveIndex,
) -> Result<(), TicketError> {
    let root = root.to_path_buf();
    let ticket = ticket.0.clone();
    let project = project.to_owned();
    let stored = stored.clone();
    tokio::task::spawn_blocking(move || reader::read(&root, &ticket, &project, &stored).map(|_| ()))
        .await
        .map_err(TicketError::archive_source)?
        .map_err(TicketError::archive_source)
}

/// Bind the verified identity to the cleanup attempt, not to its individual steps.
pub(super) async fn with_verified_attempt<F: std::future::Future>(
    ticket: &TicketId,
    project: &str,
    stored: index::ArchiveIndex,
    operation: F,
) -> F::Output {
    VERIFIED_ATTEMPT
        .scope((ticket.0.clone(), project.to_owned(), stored), operation)
        .await
}

async fn verified(root: &Path, ticket: &TicketId, project: &str) -> Result<index::ArchiveIndex, TicketError> {
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    let stored = index::get(&connection, &ticket.0)
        .await
        .map_err(TicketError::archive_source)?
        .ok_or(TicketError::ArchiveArtifactUnavailable)?;
    let cached = VERIFIED_ATTEMPT
        .try_with(|(id, owner, expected)| id == &ticket.0 && owner == project && same_identity(expected, &stored));
    match cached {
        Ok(true) => (),
        Ok(false) => return Err(TicketError::ArchiveArtifactUnavailable),
        Err(_) => verify_attempt(root, ticket, project, &stored).await?,
    }
    Ok(stored)
}

fn same_identity(left: &index::ArchiveIndex, right: &index::ArchiveIndex) -> bool {
    left.locator == right.locator && left.digest == right.digest && left.change_id == right.change_id
}

async fn unchanged(
    connection: &turso::Connection,
    ticket: &TicketId,
    expected: &index::ArchiveIndex,
) -> Result<index::ArchiveIndex, TicketError> {
    let current = index::get(connection, &ticket.0)
        .await
        .map_err(TicketError::archive_source)?
        .ok_or(TicketError::ArchiveArtifactUnavailable)?;
    if !same_identity(&current, expected) {
        return Err(TicketError::ArchiveArtifactUnavailable);
    }
    Ok(current)
}

async fn record_failure_if_verified(root: &Path, ticket: &TicketId, project: &str) {
    if verified(root, ticket, project).await.is_ok()
        && let Err(error) = record_destructive_failure(root, ticket).await
    {
        tracing::warn!(%error, "Could not record archive cleanup failure");
    }
}

/// Persist a destructive failure independently of the source-read outcome.
pub(super) async fn record_destructive_failure(root: &Path, ticket: &TicketId) -> Result<(), TicketError> {
    let database = open_local_db(root).await?;
    let mut connection = connect_database(&database).await?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let mut progress = index::get(&tx, &ticket.0)
        .await
        .map_err(TicketError::archive_source)?
        .ok_or(TicketError::ArchiveArtifactUnavailable)?
        .progress;
    progress.destructive_failed = true;
    index::advance(&tx, &ticket.0, &progress)
        .await
        .map_err(TicketError::archive_source)?;
    tx.commit().await?;
    Ok(())
}

/// Clear the failure after all destructive steps have succeeded.
pub(super) async fn clear_destructive_failure(
    root: &Path,
    ticket: &TicketId,
    project: &str,
) -> Result<(), TicketError> {
    let expected = verified(root, ticket, project).await?;
    let database = open_local_db(root).await?;
    let mut connection = connect_database(&database).await?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let mut progress = unchanged(&tx, ticket, &expected).await?.progress;
    if !(progress.sessions
        && progress.ticket_data
        && progress.documents
        && progress.tasks
        && progress.reviews
        && progress.builds
        && progress.staging)
    {
        return Err(TicketError::ArchiveArtifactUnavailable);
    }
    progress.destructive_failed = false;
    index::advance(&tx, &ticket.0, &progress)
        .await
        .map_err(TicketError::archive_source)?;
    tx.commit().await?;
    Ok(())
}

/// Remove owned Discuss sessions and retain vote-only session attribution.
pub(super) async fn purge_sessions(
    root: &Path,
    context: Option<&BusRpcContext>,
    ticket: &TicketId,
    project: &str,
) -> Result<bool, TicketError> {
    let result = purge_sessions_inner(root, context, ticket, project).await;
    if !matches!(result, Ok(true)) {
        record_failure_if_verified(root, ticket, project).await;
    }
    result
}

async fn purge_sessions_inner(
    root: &Path,
    context: Option<&BusRpcContext>,
    ticket: &TicketId,
    project: &str,
) -> Result<bool, TicketError> {
    let expected = verified(root, ticket, project).await?;
    if expected.progress.sessions {
        return Ok(true);
    }
    let database = open_local_db(root).await?;
    let mut connection = connect_database(&database).await?;
    connection
        .execute(CAPTURE_SESSIONS, (ticket.0.as_str(),))
        .await?;
    let mut rows = connection
        .query(PENDING_SESSIONS, (ticket.0.as_str(),))
        .await?;
    let mut sessions = Vec::new();
    while let Some(row) = rows.next().await? {
        sessions.push((row.get::<String>(0)?, row.get::<i64>(1)? != 0));
    }
    drop(rows);
    for (session, _) in sessions {
        if verified(root, ticket, project).await?.progress.sessions {
            return Ok(true);
        }
        let mut pending = connection
            .query(PENDING_SESSIONS, (ticket.0.as_str(),))
            .await?;
        let mut ownership = None;
        while let Some(row) = pending.next().await? {
            if row.get::<String>(0)? == session {
                ownership = Some(row.get::<i64>(1)? != 0);
                break;
            }
        }
        drop(pending);
        let Some(owned) = ownership else { continue };
        if owned {
            let Some(context) = context else { return Ok(false) };
            let session_id: DiscussSessionId = serde_json::from_value(serde_json::Value::String(session.clone()))?;
            if let Err(error) = dispatch_remove_session(
                context,
                RemoveSessionInput {
                    discuss_session_id: session_id,
                },
            )
            .await
            {
                tracing::warn!(%error, %session_id, "Archived ticket session removal left pending");
                return Ok(false);
            }
        }
        connection
            .execute(SESSION_CANCELLED, (ticket.0.as_str(), session.as_str()))
            .await?;
    }
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    tx.execute(CAPTURE_SESSIONS, (ticket.0.as_str(),)).await?;
    let mut progress = unchanged(&tx, ticket, &expected).await?.progress;
    progress.sessions = true;
    index::advance(&tx, &ticket.0, &progress)
        .await
        .map_err(TicketError::archive_source)?;
    if tx.execute(SESSIONS_STOPPED, (ticket.0.as_str(),)).await? != 1 {
        return Ok(false);
    }
    tx.commit().await?;
    Ok(true)
}

/// Remove Ticket's payload while preserving its stage skeleton and archive fence.
pub(super) async fn purge_ticket_data(root: &Path, ticket: &TicketId, project: &str) -> Result<(), TicketError> {
    let result = purge_ticket_data_inner(root, ticket, project).await;
    if result.is_err() {
        record_failure_if_verified(root, ticket, project).await;
    }
    result
}

async fn purge_ticket_data_inner(root: &Path, ticket: &TicketId, project: &str) -> Result<(), TicketError> {
    let stored = verified(root, ticket, project).await?;
    if stored.progress.ticket_data {
        return Ok(());
    }
    if !stored.progress.sessions {
        return Err(TicketError::ArchiveArtifactUnavailable);
    }
    let database = open_local_db(root).await?;
    let mut connection = connect_database(&database).await?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let current = unchanged(&tx, ticket, &stored).await?;
    if !current.progress.sessions || current.progress.ticket_data {
        return Err(TicketError::ArchiveArtifactUnavailable);
    }
    let mut shape_sql = PURGE_SHAPES.split(';').filter(|sql| !sql.trim().is_empty());
    let select = shape_sql
        .next()
        .ok_or(TicketError::ArchiveArtifactUnavailable)?;
    let delete = shape_sql
        .next()
        .ok_or(TicketError::ArchiveArtifactUnavailable)?;
    let mut rows = tx.query(select, (ticket.0.as_str(),)).await?;
    let mut paths = Vec::new();
    while let Some(row) = rows.next().await? {
        paths.push(row.get::<String>(0)?);
    }
    drop(rows);
    for path in paths {
        remove_shape_file(root, Path::new(&path))?;
    }
    tx.execute(PURGE_VALUES, (ticket.0.as_str(),)).await?;
    tx.execute(delete, (ticket.0.as_str(),)).await?;
    for sql in PURGE_BOOKKEEPING
        .split(';')
        .filter(|sql| !sql.trim().is_empty())
    {
        tx.execute(sql, (ticket.0.as_str(),)).await?;
    }
    let mut progress = current.progress;
    progress.ticket_data = true;
    index::advance(&tx, &ticket.0, &progress)
        .await
        .map_err(TicketError::archive_source)?;
    tx.commit().await?;
    Ok(())
}

/// Remove finished build logs from existing workspaces, then their ticket-owned rows.
pub(super) async fn purge_builds(
    root: &Path,
    _context: &BusRpcContext,
    ticket: &TicketId,
    project: &str,
) -> Result<(), TicketError> {
    let result = purge_builds_inner(root, ticket, project).await;
    if result.is_err() {
        record_failure_if_verified(root, ticket, project).await;
    }
    result
}

async fn purge_builds_inner(root: &Path, ticket: &TicketId, project: &str) -> Result<(), TicketError> {
    let stored = verified(root, ticket, project).await?;
    if stored.progress.builds {
        return Ok(());
    }
    let database = open_local_db(root).await?;
    let mut connection = connect_database(&database).await?;
    let mut statements = PURGE_BUILDS.split(';').filter(|sql| !sql.trim().is_empty());
    let select = statements
        .next()
        .ok_or(TicketError::ArchiveArtifactUnavailable)?;
    let delete = statements
        .next()
        .ok_or(TicketError::ArchiveArtifactUnavailable)?;
    unchanged(&connection, ticket, &stored).await?;
    let mut rows = connection.query(select, (ticket.0.as_str(),)).await?;
    let mut runs = Vec::new();
    while let Some(row) = rows.next().await? {
        runs.push((row.get::<String>(0)?, row.get::<String>(1)?));
    }
    drop(rows);
    let mut logs = Vec::new();
    for (run, _) in &runs {
        let id = uuid::Uuid::parse_str(run).map_err(TicketError::archive_source)?;
        if let Some((stdout, stderr)) = build_log_paths(root, &ticket.0, run)
            .await
            .map_err(TicketError::archive_source)?
        {
            logs.push((id, stdout, stderr));
        }
    }
    unchanged(&connection, ticket, &stored).await?;
    tokio::task::spawn_blocking(move || -> Result<(), TicketError> {
        for (id, stdout, stderr) in logs {
            remove_recorded_log(&stdout, id, "stdout")?;
            remove_recorded_log(&stderr, id, "stderr")?;
        }
        Ok(())
    })
    .await
    .map_err(TicketError::archive_source)??;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let current = unchanged(&tx, ticket, &stored).await?;
    if current.progress.builds {
        return Err(TicketError::ArchiveArtifactUnavailable);
    }
    let mut rows = tx.query(select, (ticket.0.as_str(),)).await?;
    let mut current_runs = Vec::new();
    while let Some(row) = rows.next().await? {
        current_runs.push((row.get::<String>(0)?, row.get::<String>(1)?));
    }
    drop(rows);
    runs.sort_unstable();
    current_runs.sort_unstable();
    if runs != current_runs {
        return Err(TicketError::ArchiveArtifactUnavailable);
    }
    tx.execute(delete, (ticket.0.as_str(),)).await?;
    let mut progress = current.progress;
    progress.builds = true;
    index::advance(&tx, &ticket.0, &progress)
        .await
        .map_err(TicketError::archive_source)?;
    tx.commit().await?;
    Ok(())
}

fn remove_recorded_log(path: &Path, run: uuid::Uuid, stream: &str) -> Result<(), TicketError> {
    let expected = [run.to_string().as_str(), ".", stream].concat();
    if !path.is_absolute() || path.file_name() != Some(std::ffi::OsStr::new(&expected)) {
        return Err(TicketError::ArchiveArtifactUnavailable);
    }
    let original_parent = path
        .parent()
        .ok_or(TicketError::ArchiveArtifactUnavailable)?;
    let mut parent = PathBuf::new();
    for component in original_parent.components() {
        match component {
            Component::ParentDir => {
                parent.pop();
            }
            Component::CurDir => (),
            other => parent.push(other.as_os_str()),
        }
    }
    let root = parent
        .ancestors()
        .last()
        .ok_or(TicketError::ArchiveArtifactUnavailable)?;
    let mut directory = Dir::open_ambient_dir(root, ambient_authority()).map_err(TicketError::archive_source)?;
    for component in parent.components() {
        if let std::path::Component::Normal(name) = component {
            directory = match directory.open_dir_nofollow(name) {
                Ok(directory) => directory,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(TicketError::archive_source(error)),
            };
        }
    }
    let name = path
        .file_name()
        .ok_or(TicketError::ArchiveArtifactUnavailable)?;
    let metadata = match directory.symlink_metadata(name) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(TicketError::archive_source(error)),
    };
    if !metadata.file_type().is_file() {
        return Err(TicketError::ArchiveArtifactUnavailable);
    }
    match directory.remove_file(name) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(TicketError::archive_source(error)),
    }
}

fn remove_shape_file(root: &Path, path: &Path) -> Result<(), TicketError> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(TicketError::archive_source(error)),
    };
    if !metadata.file_type().is_file() {
        return Err(TicketError::ArchiveArtifactUnavailable);
    }
    let directory = std::fs::canonicalize(root.join("ticket_shapes")).map_err(TicketError::archive_source)?;
    let parent = path
        .parent()
        .ok_or(TicketError::ArchiveArtifactUnavailable)?;
    if std::fs::canonicalize(parent).map_err(TicketError::archive_source)? != directory {
        return Err(TicketError::ArchiveArtifactUnavailable);
    }
    std::fs::remove_file(path).map_err(TicketError::archive_source)
}

/// Dispose Project-owned staging through its privileged service after verification.
pub(super) async fn purge_staging(
    root: &Path,
    service: &dyn ProjectSudoService,
    ticket: &TicketId,
    project: &str,
) -> Result<(), TicketError> {
    let result = purge_staging_inner(root, service, ticket, project).await;
    if result.is_err() {
        record_failure_if_verified(root, ticket, project).await;
    }
    result
}

async fn purge_staging_inner(
    root: &Path,
    service: &dyn ProjectSudoService,
    ticket: &TicketId,
    project: &str,
) -> Result<(), TicketError> {
    let expected = verified(root, ticket, project).await?;
    if expected.progress.staging {
        return Ok(());
    }
    service
        .purge_preserved_source(PurgePreservedSourceInput {
            ticket_id: ticket.clone(),
        })
        .await
        .map_err(TicketError::archive_source)?;
    let database = open_local_db(root).await?;
    let mut connection = connect_database(&database).await?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let mut progress = unchanged(&tx, ticket, &expected).await?.progress;
    progress.staging = true;
    index::advance(&tx, &ticket.0, &progress)
        .await
        .map_err(TicketError::archive_source)?;
    tx.commit().await?;
    Ok(())
}

/// Purge a transaction-local owner store, advancing its flag atomically with its rows.
#[derive(Clone, Copy)]
pub(super) enum StoreStep {
    Documents,
    Tasks,
    Reviews,
}

/// Verify the indexed artifact before touching an owner store. A failed attempt remains retryable.
pub(super) async fn purge_store(
    root: &Path,
    ticket: &TicketId,
    project_id: &str,
    step: StoreStep,
) -> Result<(), TicketError> {
    let result = purge_store_inner(root, ticket, project_id, step).await;
    if result.is_err() {
        record_failure_if_verified(root, ticket, project_id).await;
    }
    result
}

async fn purge_store_inner(
    root: &Path,
    ticket: &TicketId,
    project_id: &str,
    step: StoreStep,
) -> Result<(), TicketError> {
    let stored = verified(root, ticket, project_id).await?;
    let database = open_local_db(root).await?;
    let mut connection = connect_database(&database).await?;

    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let current = unchanged(&tx, ticket, &stored).await?;
    let mut progress = current.progress;
    let done = match step {
        StoreStep::Documents => progress.documents,
        StoreStep::Tasks => progress.tasks,
        StoreStep::Reviews => progress.reviews,
    };
    if done {
        return Ok(());
    }
    match step {
        StoreStep::Documents => {
            purge_ticket_workbook(&tx, ticket)
                .await
                .map_err(TicketError::archive_source)?;
            progress.documents = true;
        }
        StoreStep::Tasks => {
            purge_ticket_tasks(&tx, ticket)
                .await
                .map_err(TicketError::archive_source)?;
            progress.tasks = true;
        }
        StoreStep::Reviews => {
            purge_ticket_reviews(&tx, ticket)
                .await
                .map_err(TicketError::archive_source)?;
            progress.reviews = true;
        }
    }
    index::advance(&tx, &ticket.0, &progress)
        .await
        .map_err(TicketError::archive_source)?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{StoreStep, purge_store, purge_ticket_data, remove_recorded_log, remove_shape_file};
    use crate::ticket::TicketId;
    use crate::utils::migrations::apply_all_migrations;

    #[tokio::test]
    async fn missing_index_refuses_destructive_steps() {
        let root = tempfile::tempdir().unwrap();
        apply_all_migrations(root.path()).await.unwrap();
        let ticket = TicketId("missing".into());
        assert!(
            purge_ticket_data(root.path(), &ticket, "project")
                .await
                .is_err()
        );
        assert!(
            purge_store(root.path(), &ticket, "project", StoreStep::Documents)
                .await
                .is_err()
        );
    }

    #[test]
    fn files_are_removed_only_inside_their_owner_directory() {
        let root = tempfile::tempdir().unwrap();
        let shapes = root.path().join("ticket_shapes");
        let workspace = root.path().join("workspace");
        std::fs::create_dir_all(&shapes).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        let shape = shapes.join("shape.parquet");
        let outside = root.path().join("outside");
        std::fs::write(&shape, b"shape").unwrap();
        std::fs::write(&outside, b"keep").unwrap();
        assert!(remove_shape_file(root.path(), &outside).is_err());
        assert!(remove_recorded_log(&outside, uuid::Uuid::new_v4(), "stdout").is_err());
        assert!(outside.exists());
        remove_shape_file(root.path(), &shape).unwrap();
        remove_shape_file(root.path(), &shape).unwrap();
        assert!(!shape.exists());
    }

    #[test]
    fn recorded_external_log_is_removed_without_following_symlink_parents() {
        let root = tempfile::tempdir().unwrap();
        let id = uuid::Uuid::new_v4();
        let external = root.path().join("external");
        std::fs::create_dir(&external).unwrap();
        let log = external.join([id.to_string().as_str(), ".stdout"].concat());
        std::fs::write(&log, b"output").unwrap();
        remove_recorded_log(&log, id, "stdout").unwrap();
        assert!(!log.exists());
        remove_recorded_log(&log, id, "stdout").unwrap();
        #[cfg(unix)]
        {
            std::fs::write(&log, b"keep").unwrap();
            let link = root.path().join("link");
            std::os::unix::fs::symlink(&external, &link).unwrap();
            assert!(remove_recorded_log(&link.join(log.file_name().unwrap()), id, "stdout").is_err());
            assert!(log.exists());
        }
    }
}
