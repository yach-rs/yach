use std::path::Path;

use uuid::Uuid;

use super::store::{Item, ItemKind, ItemState, PreservedStore};
use super::sweep::{Availability, classify_io};
use crate::project::workspace::WorkspaceError;

fn item(ticket: &str, run: Uuid, stage: Option<u32>, state: ItemState, source: Option<String>) -> Item {
    Item {
        ticket_id: ticket.to_owned(),
        item_id: run.to_string(),
        execution_id: None,
        stage_number: stage.map(i64::from),
        kind: ItemKind::Logs,
        state,
        base: None,
        patch_count: None,
        location: None,
        accepted_at: None,
        source,
    }
}

/// Records the exact source paths before the run becomes terminal.
pub(crate) async fn prepare_build_logs(
    root: &Path,
    ticket: &str,
    run: Uuid,
    stage: Option<u32>,
    stdout: &Path,
    stderr: &Path,
) -> Result<(), WorkspaceError> {
    let source =
        serde_json::to_string(&(stdout, stderr)).map_err(|error| WorkspaceError::JobRecord(Box::new(error)))?;
    PreservedStore::new(root)
        .mark(&item(ticket, run, stage, ItemState::Pending, Some(source)))
        .await
}

/// Copies available streams; other read errors leave the pending capture untouched.
pub(crate) async fn stage_build_logs(
    root: &Path,
    ticket: &str,
    run: Uuid,
    stage: Option<u32>,
    stdout: &Path,
    stderr: &Path,
) -> Result<(), WorkspaceError> {
    let mut contents = Vec::new();
    for (name, path) in [("stdout", stdout), ("stderr", stderr)] {
        match tokio::fs::read(path).await {
            Ok(bytes) => contents.push((name, bytes)),
            Err(error) if classify_io(&error) == Availability::Unavailable => (),
            Err(source) => {
                return Err(WorkspaceError::WorkspaceIo {
                    path: path.to_path_buf(),
                    source,
                });
            }
        }
    }
    let store = PreservedStore::new(root);
    if contents.is_empty() {
        store
            .mark(&item(ticket, run, stage, ItemState::Absent("missing".into()), None))
            .await
    } else {
        let files: Vec<_> = contents
            .iter()
            .map(|(name, bytes)| (*name, bytes.as_slice()))
            .collect();
        store
            .stage(&item(ticket, run, stage, ItemState::Complete, None), &files)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::{prepare_build_logs, stage_build_logs};
    use crate::project::workspace::preserved::store::{ItemState, PreservedStore};
    use crate::utils::migrations::apply_all_migrations;
    use uuid::Uuid;

    #[tokio::test]
    async fn preserves_single_stream_and_records_missing_sources() {
        let root = tempfile::tempdir().unwrap();
        apply_all_migrations(root.path()).await.unwrap();
        let stdout = root.path().join("stdout-source");
        let stderr = root.path().join("stderr-source");
        std::fs::write(&stdout, b"output").unwrap();
        let run = Uuid::new_v4();
        prepare_build_logs(root.path(), "ticket", run, Some(1), &stdout, &stderr)
            .await
            .unwrap();
        let store = PreservedStore::new(root.path());
        let pending = store.list("ticket", None).await.unwrap();
        assert_eq!(pending[0].state, ItemState::Pending);
        assert!(pending[0].source.is_some());
        stage_build_logs(root.path(), "ticket", run, Some(1), &stdout, &stderr)
            .await
            .unwrap();
        stage_build_logs(root.path(), "ticket", run, Some(1), &stdout, &stderr)
            .await
            .unwrap();
        let complete = store.list("ticket", None).await.unwrap();
        assert_eq!(complete.len(), 1);
        assert_eq!(complete[0].state, ItemState::Complete);
        let paths: (std::path::PathBuf, std::path::PathBuf) =
            serde_json::from_str(complete[0].source.as_ref().unwrap()).unwrap();
        assert_eq!(paths, (stdout.clone(), stderr.clone()));
        let directory = std::path::Path::new(complete[0].location.as_ref().unwrap());
        assert_eq!(std::fs::read(directory.join("stdout")).unwrap(), b"output");
        assert!(!directory.join("stderr").exists());

        std::fs::remove_file(stdout).unwrap();
        let missing = Uuid::new_v4();
        prepare_build_logs(
            root.path(),
            "ticket",
            missing,
            Some(1),
            &root.path().join("missing"),
            &stderr,
        )
        .await
        .unwrap();
        stage_build_logs(
            root.path(),
            "ticket",
            missing,
            Some(1),
            &root.path().join("missing"),
            &stderr,
        )
        .await
        .unwrap();
        let items = store.list("ticket", None).await.unwrap();
        let absent = items
            .iter()
            .find(|item| item.item_id == missing.to_string())
            .unwrap();
        assert!(matches!(absent.state, ItemState::Absent(_)));
        let paths: (std::path::PathBuf, std::path::PathBuf) =
            serde_json::from_str(absent.source.as_ref().unwrap()).unwrap();
        assert_eq!(paths, (root.path().join("missing"), stderr.clone()));

        let failed = Uuid::new_v4();
        prepare_build_logs(root.path(), "ticket", failed, Some(1), root.path(), &stderr)
            .await
            .unwrap();
        assert!(
            stage_build_logs(root.path(), "ticket", failed, Some(1), root.path(), &stderr)
                .await
                .is_err()
        );
        assert!(
            store
                .list("ticket", None)
                .await
                .unwrap()
                .iter()
                .any(|item| item.item_id == failed.to_string() && item.state == ItemState::Pending)
        );
        store.purge("ticket").await.unwrap();
        assert!(
            prepare_build_logs(root.path(), "ticket", failed, Some(1), root.path(), &stderr)
                .await
                .is_err()
        );
    }
}
