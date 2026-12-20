//! Recovery and settlement of preserved-source captures.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use aves::flow::FlowExecutionId;
use aves::utils::database::connect_database;
use jj_lib::settings::UserSettings;
use uuid::Uuid;

use super::super::{WorkspaceError, landing};
use super::store::{Item, ItemKind, ItemState, PreservedStore};
use crate::ticket::archive_artifact::{finished_build_ids, finished_build_tickets, is_indexed};
use crate::utils::database::open_local_db;

const PENDING_TICKETS: &str = include_str!("../queries/preserved_pending_tickets.sql");

/// Whether an item can be retried, is permanently unavailable, or must be checked again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Availability {
    Present,
    Unavailable,
    Ambiguous,
}

/// Classifies only errors that establish permanent unavailability as absent.
pub(crate) fn classify_io(error: &std::io::Error) -> Availability {
    match error.kind() {
        ErrorKind::NotFound | ErrorKind::PermissionDenied | ErrorKind::InvalidData | ErrorKind::UnexpectedEof => {
            Availability::Unavailable
        }
        _ => Availability::Ambiguous,
    }
}

async fn path_availability(path: &Path, directory: bool) -> Availability {
    let result = if directory {
        tokio::fs::read_dir(path).await.map(|_| ())
    } else {
        tokio::fs::File::open(path).await.map(|_| ())
    };
    match result {
        Ok(()) => Availability::Present,
        Err(error) => classify_io(&error),
    }
}

type PatchSource = (PathBuf, String, bool, Option<String>, String, u32);
type TreeSource = (PathBuf, String);
type LogSource = (PathBuf, PathBuf);

async fn availability(item: &Item) -> Availability {
    let Some(source) = item.source.as_deref() else {
        return Availability::Unavailable;
    };
    match item.kind {
        ItemKind::Patches => match serde_json::from_str::<PatchSource>(source) {
            Ok((path, _, _, _, _, _)) => path_availability(&path, true).await,
            Err(_) => Availability::Unavailable,
        },
        ItemKind::Tree => match serde_json::from_str::<TreeSource>(source) {
            Ok((path, _)) => path_availability(&path, true).await,
            Err(_) => Availability::Unavailable,
        },
        ItemKind::Logs => match serde_json::from_str::<LogSource>(source) {
            Ok((out, err)) => {
                let a = path_availability(&out, false).await;
                let b = path_availability(&err, false).await;
                match (a, b) {
                    (Availability::Ambiguous, _) | (_, Availability::Ambiguous) => Availability::Ambiguous,
                    (Availability::Present, _) | (_, Availability::Present) => Availability::Present,
                    _ => Availability::Unavailable,
                }
            }
            Err(_) => Availability::Unavailable,
        },
    }
}

fn is_source_path(item: &Item, path: &Path) -> bool {
    let Some(source) = item.source.as_deref() else {
        return false;
    };
    match item.kind {
        ItemKind::Patches => {
            serde_json::from_str::<PatchSource>(source).is_ok_and(|(mount, ..)| path.starts_with(mount))
        }
        ItemKind::Tree => serde_json::from_str::<TreeSource>(source).is_ok_and(|(mount, _)| path.starts_with(mount)),
        ItemKind::Logs => serde_json::from_str::<LogSource>(source).is_ok_and(|(out, err)| path == out || path == err),
    }
}

async fn retry(root: &Path, settings: &UserSettings, item: &Item) -> Result<(), WorkspaceError> {
    let source = item
        .source
        .as_deref()
        .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
    let stage = item.stage_number.and_then(|n| u32::try_from(n).ok());
    match item.kind {
        ItemKind::Patches => {
            let (mount, base, delegated, head, ticket, source_stage): PatchSource =
                serde_json::from_str(source).map_err(box_error)?;
            let execution = FlowExecutionId(Uuid::parse_str(&item.item_id).map_err(box_error)?);
            if ticket != item.ticket_id || stage != Some(source_stage) {
                return Err(WorkspaceError::JobRecordDescriptorInvalid);
            }
            let delegated_head = delegated.then_some(head.as_deref());
            landing::stage_capture_patches(
                root,
                settings,
                &mount,
                landing::PatchCaptureIdentity {
                    ticket: &ticket,
                    stage: source_stage,
                    execution,
                    base: &base,
                    delegated_head,
                },
            )
            .await
        }
        ItemKind::Tree => {
            let (mount, commit): TreeSource = serde_json::from_str(source).map_err(box_error)?;
            let execution = FlowExecutionId(Uuid::parse_str(&item.item_id).map_err(box_error)?);
            landing::stage_accepted_tree(
                root,
                settings,
                &mount,
                &item.ticket_id,
                stage.ok_or(WorkspaceError::JobRecordDescriptorInvalid)?,
                execution,
                &commit,
            )
            .await
        }
        ItemKind::Logs => {
            let (stdout, stderr): LogSource = serde_json::from_str(source).map_err(box_error)?;
            let run = Uuid::parse_str(&item.item_id).map_err(box_error)?;
            super::logs::stage_build_logs(root, &item.ticket_id, run, stage, &stdout, &stderr).await
        }
    }
}

fn box_error(error: impl std::error::Error + Send + Sync + 'static) -> WorkspaceError {
    WorkspaceError::JobRecord(Box::new(error))
}

fn belongs_to_execution(item: &Item, execution: &str, workspace: &Path) -> bool {
    if item.execution_id.as_deref() == Some(execution) {
        return true;
    }
    if item.kind != ItemKind::Logs {
        return false;
    }
    item.source
        .as_deref()
        .and_then(|source| serde_json::from_str::<LogSource>(source).ok())
        .is_some_and(|(stdout, stderr)| stdout.starts_with(workspace) || stderr.starts_with(workspace))
}

/// Settle only evidence whose source would be removed by this execution's release.
pub(in crate::project::workspace) async fn execution_settled(
    root: &Path,
    settings: &UserSettings,
    ticket: &str,
    execution: &str,
    workspace: &Path,
) -> Result<bool, WorkspaceError> {
    settle(root, settings, ticket, Some((execution, workspace))).await
}

/// Retries the ticket's pending captures. Complete and durable absence are settled;
/// transient failures and still-pending captures remain unsettled.
pub(crate) async fn ticket_settled(root: &Path, settings: &UserSettings, ticket: &str) -> Result<bool, WorkspaceError> {
    settle(root, settings, ticket, None).await
}

async fn settle(
    root: &Path,
    settings: &UserSettings,
    ticket: &str,
    scope: Option<(&str, &Path)>,
) -> Result<bool, WorkspaceError> {
    if is_indexed(root, ticket).await.map_err(box_error)? {
        return Ok(true);
    }
    let store = PreservedStore::new(root);
    let builds = finished_build_ids(root, ticket).await.map_err(box_error)?;
    let indexed = store.list(ticket, None).await?;
    let mut relevant_builds = Vec::new();
    for (run, stage, workspace, project, destination) in &builds {
        if let Some(item) = indexed
            .iter()
            .find(|item| item.kind == ItemKind::Logs && item.item_id == *run)
        {
            if scope.is_none_or(|(execution, workspace)| belongs_to_execution(item, execution, workspace)) {
                relevant_builds.push(run.clone());
            }
            continue;
        }
        let id = Uuid::parse_str(run).map_err(box_error)?;
        let (stdout, stderr) = if let Some(destination) = destination {
            crate::ticket::recorded_log_paths(destination, id)
        } else {
            let db = open_local_db(root).await?;
            let connection = connect_database(&db).await?;
            let mut rows = connection
                .query(crate::project::GET_PROJECT_SQL, (project.as_str(),))
                .await
                .map_err(box_error)?;
            let row = rows
                .next()
                .await
                .map_err(box_error)?
                .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
            let log_dir: Option<String> = row.get(7).map_err(box_error)?;
            crate::ticket::build_log_paths(Path::new(workspace), log_dir.as_deref(), id)
        };
        if scope.is_some_and(|(_, workspace)| !stdout.starts_with(workspace) && !stderr.starts_with(workspace)) {
            continue;
        }
        relevant_builds.push(run.clone());
        let stage = stage.map(u32::try_from).transpose().map_err(box_error)?;
        super::logs::prepare_build_logs(root, ticket, id, stage, &stdout, &stderr).await?;
    }
    for mut item in store.list(ticket, None).await? {
        if item.state != ItemState::Pending {
            continue;
        }
        if scope.is_some_and(|(execution, workspace)| !belongs_to_execution(&item, execution, workspace)) {
            continue;
        }
        if item.kind == ItemKind::Logs && !builds.iter().any(|(run, _, _, _, _)| *run == item.item_id) {
            continue;
        }
        match availability(&item).await {
            Availability::Unavailable => {
                item.state = ItemState::Absent("source_unavailable".into());
                store.mark(&item).await?;
            }
            Availability::Present => match retry(root, settings, &item).await {
                Ok(()) => {}
                Err(
                    WorkspaceError::BackingObjectsMissing(_)
                    | WorkspaceError::RootGitCommitKeyInvalid
                    | WorkspaceError::JobRecordDescriptorInvalid,
                ) => {
                    item.state = ItemState::Absent("source_unavailable".into());
                    store.mark(&item).await?;
                }
                Err(WorkspaceError::WorkspaceIo { path, source })
                    if is_source_path(&item, &path) && classify_io(&source) == Availability::Unavailable =>
                {
                    item.state = ItemState::Absent("source_unavailable".into());
                    store.mark(&item).await?;
                }
                Err(error) => tracing::debug!(%error, "preserved source capture deferred"),
            },
            Availability::Ambiguous => {}
        }
    }
    let items = store.list(ticket, None).await?;
    if items.iter().any(|item| {
        item.state == ItemState::Pending
            && scope.is_none_or(|(execution, workspace)| belongs_to_execution(item, execution, workspace))
    }) {
        return Ok(false);
    }
    Ok(relevant_builds.iter().all(|run| {
        items
            .iter()
            .any(|item| item.kind == ItemKind::Logs && item.item_id == *run)
    }))
}

/// Recovers pending indexed captures, isolating failures by ticket.
pub(in crate::project::workspace) async fn sweep(root: &Path, settings: &UserSettings) -> Result<(), WorkspaceError> {
    let db = open_local_db(root).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection
        .query(PENDING_TICKETS, ())
        .await
        .map_err(box_error)?;
    let mut tickets = Vec::new();
    while let Some(row) = rows.next().await.map_err(box_error)? {
        tickets.push(row.get::<String>(0).map_err(box_error)?);
    }
    tickets.extend(finished_build_tickets(root).await.map_err(box_error)?);
    tickets.sort_unstable();
    tickets.dedup();
    for ticket in tickets {
        if let Err(error) = ticket_settled(root, settings, &ticket).await {
            tracing::debug!(%error, "preserved source recovery deferred");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Availability, classify_io, execution_settled, ticket_settled};
    use crate::project::workspace::preserved::logs::prepare_build_logs;
    use crate::project::workspace::preserved::store::{Item, ItemKind, ItemState, PreservedStore};
    use crate::utils::database::open_local_db;
    use crate::utils::migrations::apply_all_migrations;
    use aves::utils::database::connect_database;
    use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
    use jj_lib::settings::UserSettings;
    use std::io::{Error, ErrorKind};
    use uuid::Uuid;

    #[test]
    fn only_verified_unavailability_is_terminal() {
        for kind in [ErrorKind::NotFound, ErrorKind::PermissionDenied, ErrorKind::InvalidData] {
            assert_eq!(classify_io(&Error::from(kind)), Availability::Unavailable);
        }
        for kind in [ErrorKind::Interrupted, ErrorKind::TimedOut, ErrorKind::WouldBlock] {
            assert_eq!(classify_io(&Error::from(kind)), Availability::Ambiguous);
        }
    }

    #[tokio::test]
    async fn release_checks_only_its_execution_and_workspace_logs() {
        let root = tempfile::tempdir().unwrap();
        apply_all_migrations(root.path()).await.unwrap();
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(user);
        let settings = UserSettings::from_config_and_home_dir(config, None).unwrap();
        let store = PreservedStore::new(root.path());
        let other = Uuid::new_v4().to_string();
        let current = Uuid::new_v4().to_string();
        let mount = root.path().join("current");
        std::fs::create_dir(&mount).unwrap();
        std::fs::write(mount.join("stdout"), b"pending").unwrap();
        let patch = Item {
            ticket_id: "ticket".into(),
            item_id: other.clone(),
            execution_id: Some(other),
            stage_number: Some(1),
            kind: ItemKind::Patches,
            state: ItemState::Pending,
            base: None,
            patch_count: None,
            location: None,
            accepted_at: None,
            source: None,
        };
        store.mark(&patch).await.unwrap();
        assert!(
            execution_settled(root.path(), &settings, "ticket", &current, &mount)
                .await
                .unwrap()
        );
        assert_eq!(store.list("ticket", None).await.unwrap()[0].state, ItemState::Pending);

        let log = Item {
            ticket_id: "ticket".into(),
            item_id: Uuid::new_v4().to_string(),
            execution_id: None,
            stage_number: Some(1),
            kind: ItemKind::Logs,
            state: ItemState::Pending,
            base: None,
            patch_count: None,
            location: None,
            accepted_at: None,
            source: Some(serde_json::to_string(&(mount.join("stdout"), mount.join("stderr"))).unwrap()),
        };
        store.mark(&log).await.unwrap();
        assert!(
            !execution_settled(root.path(), &settings, "ticket", &current, &mount)
                .await
                .unwrap()
        );
        assert!(
            execution_settled(root.path(), &settings, "ticket", &current, &root.path().join("another"))
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn pending_logs_are_retried_or_marked_absent() {
        let root = tempfile::tempdir().unwrap();
        apply_all_migrations(root.path()).await.unwrap();
        let mut config = StackedConfig::with_defaults();
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        config.add_layer(user);
        let settings = UserSettings::from_config_and_home_dir(config, None).unwrap();
        let stdout = root.path().join("stdout");
        let missing = root.path().join("missing");
        std::fs::write(&stdout, b"log").unwrap();
        let present_id = Uuid::new_v4();
        let missing_id = Uuid::new_v4();
        let db = open_local_db(root.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        conn.execute("INSERT INTO tickets(id, project_id, title, state, current_stage, shape_path) VALUES ('ticket', 'project', 'fixture', 'completed', 1, 'shape')", ()).await.unwrap();
        for id in [present_id, missing_id] {
            conn.execute("INSERT INTO ticket_build_runs(run_id, ticket_id, stage_number, machine_id, workspace_identity, build_work_item_id, build_name, state, started_at, finished_at) VALUES (?1, 'ticket', 1, 'machine', 'workspace', 'build', 'build', 'succeeded', 1, 2)", (id.to_string(),)).await.unwrap();
        }
        prepare_build_logs(root.path(), "ticket", present_id, Some(1), &stdout, &missing)
            .await
            .unwrap();
        prepare_build_logs(root.path(), "ticket", missing_id, Some(1), &missing, &missing)
            .await
            .unwrap();
        assert!(
            ticket_settled(root.path(), &settings, "ticket")
                .await
                .unwrap()
        );
        let items = PreservedStore::new(root.path())
            .list("ticket", None)
            .await
            .unwrap();
        assert!(
            items
                .iter()
                .any(|item| item.item_id == present_id.to_string() && item.state == ItemState::Complete)
        );
        assert!(
            items
                .iter()
                .any(|item| item.item_id == missing_id.to_string() && matches!(item.state, ItemState::Absent(_)))
        );
    }

    #[tokio::test]
    async fn finished_remote_logs_use_recorded_destination() {
        let root = tempfile::tempdir().unwrap();
        apply_all_migrations(root.path()).await.unwrap();
        let mut config = StackedConfig::with_defaults();
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        config.add_layer(user);
        let settings = UserSettings::from_config_and_home_dir(config, None).unwrap();
        let destination = root.path().join("received");
        std::fs::create_dir(&destination).unwrap();
        let id = Uuid::new_v4();
        let destination = destination.to_str().unwrap();
        let (stdout, stderr) = crate::ticket::recorded_log_paths(destination, id);
        std::fs::write(&stdout, b"remote stdout").unwrap();
        std::fs::write(&stderr, b"remote stderr").unwrap();
        let db = open_local_db(root.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        conn.execute("INSERT INTO tickets(id, project_id, title, state, current_stage, shape_path) VALUES ('ticket', 'project', 'fixture', 'completed', 1, 'shape')", ()).await.unwrap();
        conn.execute("INSERT INTO ticket_build_runs(run_id, ticket_id, stage_number, machine_id, workspace_identity, build_work_item_id, build_name, state, started_at, finished_at, log_destination) VALUES (?1, 'ticket', 1, 'machine', 'workspace', 'build', 'build', 'succeeded', 1, 2, ?2)", (id.to_string(), destination)).await.unwrap();
        assert!(
            ticket_settled(root.path(), &settings, "ticket")
                .await
                .unwrap()
        );
        let items = PreservedStore::new(root.path())
            .list("ticket", None)
            .await
            .unwrap();
        let item = items
            .iter()
            .find(|item| item.item_id == id.to_string())
            .unwrap();
        assert_eq!(item.state, ItemState::Complete);
        let recorded: (std::path::PathBuf, std::path::PathBuf) =
            serde_json::from_str(item.source.as_deref().unwrap()).unwrap();
        assert_eq!(recorded, (stdout, stderr));
    }
}
