//! Index-gated disposal of the Project-owned staging area.

use std::path::{Path, PathBuf};

use super::store::{ItemKind, PreservedStore};
use crate::project::workspace::WorkspaceError;
use crate::ticket::archive_artifact::is_indexed;

/// Return the original paths recorded for a ticket-owned build, if known.
pub(crate) async fn build_log_paths(
    root: &Path,
    ticket: &str,
    run: &str,
) -> Result<Option<(PathBuf, PathBuf)>, WorkspaceError> {
    let items = PreservedStore::new(root).list(ticket, None).await?;
    let Some(source) = items
        .into_iter()
        .find(|item| item.kind == ItemKind::Logs && item.item_id == run)
        .and_then(|item| item.source)
    else {
        return Ok(None);
    };
    serde_json::from_str(&source)
        .map(Some)
        .map_err(|error| WorkspaceError::JobRecord(Box::new(error)))
}

/// Tombstones the ticket and removes all staging after artifact verification.
pub(in crate::project) async fn purge(root: &Path, ticket: &str) -> Result<(), WorkspaceError> {
    if !is_indexed(root, ticket)
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
    {
        return Err(WorkspaceError::LandingIncomplete);
    }
    PreservedStore::new(root).purge(ticket).await
}

#[cfg(test)]
mod tests {
    use super::purge;
    use crate::project::workspace::preserved::store::{Item, ItemKind, ItemState, PreservedStore};
    use crate::utils::database::open_local_db;
    use crate::utils::migrations::apply_all_migrations;
    use aves::utils::database::connect_database;

    #[tokio::test]
    async fn refuses_to_purge_before_the_artifact_is_indexed() {
        let root = tempfile::tempdir().unwrap();
        apply_all_migrations(root.path()).await.unwrap();
        let store = PreservedStore::new(root.path());
        let item = Item {
            ticket_id: "ticket".into(),
            item_id: "run".into(),
            execution_id: None,
            stage_number: None,
            kind: ItemKind::Logs,
            state: ItemState::Pending,
            base: None,
            patch_count: None,
            location: None,
            accepted_at: None,
            source: None,
        };
        store.mark(&item).await.unwrap();
        assert!(purge(root.path(), "ticket").await.is_err());
        assert_eq!(store.list("ticket", None).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn indexed_ticket_purge_removes_every_kind_and_fences_retries() {
        let root = tempfile::tempdir().unwrap();
        apply_all_migrations(root.path()).await.unwrap();
        let database = open_local_db(root.path()).await.unwrap();
        let conn = connect_database(&database).await.unwrap();
        conn.execute("INSERT INTO tickets(id, project_id, title, state, current_stage, shape_path) VALUES ('ticket', 'project', 'fixture', 'completed', 1, 'shape')", ()).await.unwrap();
        conn.execute("INSERT INTO ticket_archives(ticket_id) VALUES ('ticket')", ())
            .await
            .unwrap();
        conn.execute("INSERT INTO ticket_archive_index(ticket_id, artifact_locator, artifact_digest, change_id) VALUES ('ticket', 'artifact', 'digest', 'change')", ()).await.unwrap();
        let store = PreservedStore::new(root.path());
        for kind in [ItemKind::Patches, ItemKind::Tree, ItemKind::Logs] {
            let id = if kind == ItemKind::Logs { "run" } else { "execution" };
            let item = Item {
                ticket_id: "ticket".into(),
                item_id: id.into(),
                execution_id: (kind != ItemKind::Logs).then(|| id.into()),
                stage_number: (kind != ItemKind::Logs).then_some(1),
                kind,
                state: ItemState::Complete,
                base: None,
                patch_count: None,
                location: None,
                accepted_at: (kind == ItemKind::Tree).then_some(1),
                source: None,
            };
            let name = if kind == ItemKind::Logs { "stdout" } else { "data" };
            store.stage(&item, &[(name, b"evidence")]).await.unwrap();
        }
        let items = store.list("ticket", None).await.unwrap();
        let locations: Vec<_> = items
            .iter()
            .map(|item| item.location.clone().unwrap())
            .collect();
        purge(root.path(), "ticket").await.unwrap();
        purge(root.path(), "ticket").await.unwrap();
        assert!(store.list("ticket", None).await.unwrap().is_empty());
        assert!(
            locations
                .iter()
                .all(|path| !std::path::Path::new(path).exists())
        );
        let mut retry = items[0].clone();
        retry.state = ItemState::Pending;
        retry.location = None;
        assert!(store.mark(&retry).await.is_err());
    }
}
