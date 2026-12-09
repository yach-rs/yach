use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use aves::utils::database::connect_database;
use tokio::sync::Mutex as AsyncMutex;
use turso::transaction::TransactionBehavior;

use crate::project::workspace::WorkspaceError;
use crate::utils::database::open_local_db;

const UPSERT: &str = include_str!("../queries/preserved_staging_upsert.sql");
const LIST: &str = include_str!("../queries/preserved_staging_list.sql");
const PURGED: &str = include_str!("../queries/preserved_staging_state.sql");
const DELETE_TREE: &str = include_str!("../queries/preserved_staging_delete_tree.sql");
const DELETE_ALL: &str = include_str!("../queries/preserved_staging_purge.sql");
const TOMBSTONE: &str = include_str!("../queries/preserved_staging_tombstone.sql");

type GuardMap = HashMap<PathBuf, Weak<AsyncMutex<()>>>;
static GUARDS: OnceLock<Mutex<GuardMap>> = OnceLock::new();

/// An indexed source and its staged contents, never its original workspace location.
pub(crate) struct StagedItem {
    pub(crate) id: String,
    pub(crate) stage: Option<i64>,
    pub(crate) kind: ItemKind,
    pub(crate) value: StagedValue,
}

pub(crate) enum StagedValue {
    Pending,
    Absent(String),
    Patches {
        base: String,
        patches: Vec<Vec<u8>>,
    },
    Logs {
        stdout: Option<Vec<u8>>,
        stderr: Option<Vec<u8>>,
    },
    Tree {
        commit: String,
        files: Vec<super::tree::TreeFile>,
    },
}

/// Reads only the durable staging area for one ticket.
pub(crate) async fn read_preserved(root: &Path, ticket: &str) -> Result<Vec<StagedItem>, WorkspaceError> {
    let store = PreservedStore::new(root);
    let guard = store.guard(ticket);
    let _lock = guard.lock().await;
    let mut result = Vec::new();
    for item in store.list(ticket, None).await? {
        if item.kind == ItemKind::Tree && matches!(&item.state, ItemState::Absent(reason) if reason == "superseded") {
            continue;
        }
        let value = match &item.state {
            ItemState::Pending => StagedValue::Pending,
            ItemState::Absent(reason) => StagedValue::Absent(reason.clone()),
            ItemState::Complete => {
                let dir = store.item_dir(&item);
                if item.location.as_deref() != dir.to_str() {
                    return Err(WorkspaceError::JobRecordDescriptorInvalid);
                }
                match item.kind {
                    ItemKind::Patches => {
                        let (base, patches) = super::patches::decode(&dir.join("data"))?;
                        if item.base.as_deref() != Some(base.as_str())
                            || item.patch_count != i64::try_from(patches.len()).ok()
                        {
                            return Err(WorkspaceError::JobRecordDescriptorInvalid);
                        }
                        StagedValue::Patches { base, patches }
                    }
                    ItemKind::Tree => {
                        let (commit, files) = super::tree::decode(&dir.join("data"))?;
                        StagedValue::Tree { commit, files }
                    }
                    ItemKind::Logs => {
                        let stdout = read_optional(&dir.join("stdout"))?;
                        let stderr = read_optional(&dir.join("stderr"))?;
                        if stdout.is_none() && stderr.is_none() {
                            return Err(WorkspaceError::JobRecordDescriptorInvalid);
                        }
                        StagedValue::Logs { stdout, stderr }
                    }
                }
            }
        };
        result.push(StagedItem {
            id: item.item_id,
            stage: item.stage_number,
            kind: item.kind,
            value,
        });
    }
    Ok(result)
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, WorkspaceError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(path, error)),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ItemKind {
    Patches,
    Logs,
    Tree,
}

impl ItemKind {
    fn name(self) -> &'static str {
        match self {
            Self::Patches => "patches",
            Self::Logs => "logs",
            Self::Tree => "tree",
        }
    }

    fn parse(value: &str) -> Result<Self, WorkspaceError> {
        match value {
            "patches" => Ok(Self::Patches),
            "logs" => Ok(Self::Logs),
            "tree" => Ok(Self::Tree),
            _ => Err(WorkspaceError::JobRecordDescriptorInvalid),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::project::workspace) enum ItemState {
    Pending,
    Complete,
    Absent(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::project::workspace) struct Item {
    pub(in crate::project::workspace) ticket_id: String,
    /// Execution id for patches and trees; build run id for logs.
    pub(in crate::project::workspace) item_id: String,
    pub(in crate::project::workspace) execution_id: Option<String>,
    pub(in crate::project::workspace) stage_number: Option<i64>,
    pub(in crate::project::workspace) kind: ItemKind,
    pub(in crate::project::workspace) state: ItemState,
    pub(in crate::project::workspace) base: Option<String>,
    pub(in crate::project::workspace) patch_count: Option<i64>,
    pub(in crate::project::workspace) location: Option<String>,
    pub(in crate::project::workspace) accepted_at: Option<i64>,
    pub(in crate::project::workspace) source: Option<String>,
}

#[derive(Clone)]
pub(in crate::project::workspace) struct PreservedStore {
    root: PathBuf,
}

impl PreservedStore {
    pub(in crate::project::workspace) fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }

    fn ticket_dir(&self, ticket: &str) -> PathBuf {
        self.root
            .join("preserved_source")
            .join(blake3::hash(ticket.as_bytes()).to_hex().as_str())
    }

    fn guard(&self, ticket: &str) -> Arc<AsyncMutex<()>> {
        let key = self.ticket_dir(ticket);
        let mut guards = GUARDS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guards.retain(|_, guard| guard.strong_count() != 0);
        if let Some(guard) = guards.get(&key).and_then(Weak::upgrade) {
            return guard;
        }
        let guard = Arc::new(AsyncMutex::new(()));
        guards.insert(key, Arc::downgrade(&guard));
        guard
    }

    /// Reads indexed items, optionally restricted to one execution.
    pub(in crate::project::workspace) async fn list(
        &self,
        ticket: &str,
        execution: Option<&str>,
    ) -> Result<Vec<Item>, WorkspaceError> {
        let db = open_local_db(&self.root).await?;
        let connection = connect_database(&db).await?;
        let mut rows = connection
            .query(LIST, (ticket, execution))
            .await
            .map_err(db_error)?;
        let mut items = Vec::new();
        while let Some(row) = rows.next().await.map_err(db_error)? {
            let state: String = row.get(4).map_err(db_error)?;
            let reason: Option<String> = row.get(8).map_err(db_error)?;
            let state = match (state.as_str(), reason) {
                ("pending", None) => ItemState::Pending,
                ("complete", None) => ItemState::Complete,
                ("absent", Some(reason)) => ItemState::Absent(reason),
                _ => return Err(WorkspaceError::JobRecordDescriptorInvalid),
            };
            items.push(Item {
                ticket_id: ticket.to_owned(),
                item_id: row.get(0).map_err(db_error)?,
                execution_id: row.get(1).map_err(db_error)?,
                stage_number: row.get(2).map_err(db_error)?,
                kind: ItemKind::parse(&row.get::<String>(3).map_err(db_error)?)?,
                state,
                base: row.get(5).map_err(db_error)?,
                patch_count: row.get(6).map_err(db_error)?,
                location: row.get(7).map_err(db_error)?,
                accepted_at: row.get(9).map_err(db_error)?,
                source: row.get(10).map_err(db_error)?,
            });
        }
        Ok(items)
    }

    /// Records pending or verified absent evidence without inventing bytes.
    pub(in crate::project::workspace) async fn mark(&self, item: &Item) -> Result<(), WorkspaceError> {
        if matches!(item.state, ItemState::Complete) || item.location.is_some() {
            return Err(WorkspaceError::JobRecordDescriptorInvalid);
        }
        self.put(item, None).await
    }

    /// Stores patches/tree as one file, or logs as stdout and stderr files.
    pub(in crate::project::workspace) async fn stage(
        &self,
        item: &Item,
        files: &[(&str, &[u8])],
    ) -> Result<(), WorkspaceError> {
        let valid = match item.kind {
            ItemKind::Logs => matches!(
                files,
                [("stdout", _)] | [("stderr", _)] | [("stdout", _), ("stderr", _)]
            ),
            ItemKind::Patches | ItemKind::Tree => files.len() == 1 && files[0].0 == "data",
        };
        if !valid || !matches!(item.state, ItemState::Complete) {
            return Err(WorkspaceError::JobRecordDescriptorInvalid);
        }
        self.put(item, Some(files)).await
    }

    async fn put(&self, item: &Item, files: Option<&[(&str, &[u8])]>) -> Result<(), WorkspaceError> {
        if item.ticket_id.is_empty()
            || item.item_id.is_empty()
            || (item.kind != ItemKind::Logs && (item.execution_id.is_none() || item.stage_number.is_none()))
            || (item.kind != ItemKind::Logs && item.execution_id.as_deref() != Some(item.item_id.as_str()))
            || (item.kind == ItemKind::Tree) != item.accepted_at.is_some()
        {
            return Err(WorkspaceError::JobRecordDescriptorInvalid);
        }
        let guard = self.guard(&item.ticket_id);
        let mut lock = Some(guard.lock_owned().await);
        let db = open_local_db(&self.root).await?;
        let mut connection = connect_database(&db).await?;
        let mut rows = connection
            .query(PURGED, (item.ticket_id.as_str(),))
            .await
            .map_err(db_error)?;
        let purged: i64 = rows
            .next()
            .await
            .map_err(db_error)?
            .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?
            .get(0)
            .map_err(db_error)?;
        drop(rows);
        if purged != 0 {
            return Err(WorkspaceError::JobRecordDescriptorInvalid);
        }
        // Avoid touching files for terminal or superseded attempts. The transaction below
        // repeats these checks because another process may have changed the index.
        let existing = self.list(&item.ticket_id, None).await?;
        let mut verify_only = false;
        for old in &existing {
            if old.kind != item.kind || (old.item_id != item.item_id && item.kind != ItemKind::Tree) {
                continue;
            }
            if item.kind == ItemKind::Tree && matches!(&old.state, ItemState::Absent(reason) if reason == "superseded")
            {
                if old.item_id == item.item_id {
                    return Ok(());
                }
                continue;
            }
            if item.kind == ItemKind::Tree && old.item_id != item.item_id {
                if (old.accepted_at, old.execution_id.as_deref()) >= (item.accepted_at, item.execution_id.as_deref()) {
                    return Ok(());
                }
            } else {
                if old.execution_id != item.execution_id
                    || old.stage_number != item.stage_number
                    || old.base != item.base
                    || old.patch_count != item.patch_count
                    || old.accepted_at != item.accepted_at
                {
                    return Err(WorkspaceError::JobRecordExecutionMismatch);
                }
                if matches!(old.state, ItemState::Absent(_)) {
                    return Ok(());
                }
                verify_only = matches!(old.state, ItemState::Complete);
            }
        }
        let location = if let Some(files) = files {
            let store = self.clone();
            let item = item.clone();
            let files: Vec<(String, Vec<u8>)> = files
                .iter()
                .map(|(name, bytes)| ((*name).to_owned(), bytes.to_vec()))
                .collect();
            let held = lock.take().expect("ticket lock held");
            let (held, result) = tokio::task::spawn_blocking(move || {
                let result = store.prepare_files(&item, &files, verify_only);
                (held, result)
            })
            .await
            .map_err(WorkspaceError::JobRecordWorker)?;
            lock = Some(held);
            Some(result?)
        } else {
            None
        };
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await
            .map_err(db_error)?;
        let mut rows = tx
            .query(PURGED, (item.ticket_id.as_str(),))
            .await
            .map_err(db_error)?;
        let purged: i64 = rows
            .next()
            .await
            .map_err(db_error)?
            .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?
            .get(0)
            .map_err(db_error)?;
        drop(rows);
        if purged != 0 {
            return Err(WorkspaceError::JobRecordDescriptorInvalid);
        }
        let mut rows = tx
            .query(LIST, (item.ticket_id.as_str(), None::<&str>))
            .await
            .map_err(db_error)?;
        let mut old_tree: Option<String> = None;
        while let Some(row) = rows.next().await.map_err(db_error)? {
            let kind: String = row.get(3).map_err(db_error)?;
            let id: String = row.get(0).map_err(db_error)?;
            if kind == item.kind.name() && (id == item.item_id || item.kind == ItemKind::Tree) {
                let state: String = row.get(4).map_err(db_error)?;
                let reason: Option<String> = row.get(8).map_err(db_error)?;
                if item.kind == ItemKind::Tree && state == "absent" && reason.as_deref() == Some("superseded") {
                    if id == item.item_id {
                        return Ok(());
                    }
                    continue;
                }
                let old_execution: Option<String> = row.get(1).map_err(db_error)?;
                let old_time: Option<i64> = row.get(9).map_err(db_error)?;
                if item.kind == ItemKind::Tree && id != item.item_id {
                    if (old_time, old_execution.as_deref()) >= (item.accepted_at, item.execution_id.as_deref()) {
                        return Ok(());
                    }
                    old_tree = Some(id);
                } else {
                    if old_execution != item.execution_id
                        || row.get::<Option<i64>>(2).map_err(db_error)? != item.stage_number
                        || row.get::<Option<String>>(5).map_err(db_error)? != item.base
                        || row.get::<Option<i64>>(6).map_err(db_error)? != item.patch_count
                        || old_time != item.accepted_at
                    {
                        return Err(WorkspaceError::JobRecordExecutionMismatch);
                    }
                    if state != "pending" {
                        drop(rows);
                        drop(tx);
                        if item.kind == ItemKind::Tree {
                            self.cleanup_trees_async(item, lock.take().expect("ticket lock held"))
                                .await?;
                        }
                        return Ok(());
                    }
                }
            }
        }
        drop(rows);
        if item.kind == ItemKind::Tree && old_tree.is_some() {
            tx.execute(DELETE_TREE, (item.ticket_id.as_str(),))
                .await
                .map_err(db_error)?;
        }
        let (state, reason) = match &item.state {
            ItemState::Pending => ("pending", None),
            ItemState::Complete => ("complete", None),
            ItemState::Absent(reason) if !reason.is_empty() => ("absent", Some(reason.as_str())),
            ItemState::Absent(_) => return Err(WorkspaceError::JobRecordDescriptorInvalid),
        };
        tx.execute(
            UPSERT,
            turso::params![
                item.ticket_id.as_str(),
                item.item_id.as_str(),
                item.execution_id.as_deref(),
                item.stage_number,
                item.kind.name(),
                state,
                item.base.as_deref(),
                item.patch_count,
                location.as_deref(),
                reason,
                item.accepted_at,
                item.source.as_deref()
            ],
        )
        .await
        .map_err(db_error)?;
        tx.commit().await.map_err(db_error)?;
        if item.kind == ItemKind::Tree {
            self.cleanup_trees_async(item, lock.take().expect("ticket lock held"))
                .await?;
        }
        Ok(())
    }

    fn prepare_files(
        &self,
        item: &Item,
        files: &[(String, Vec<u8>)],
        verify_only: bool,
    ) -> Result<String, WorkspaceError> {
        let dir = self.item_dir(item);
        if verify_only {
            for (name, bytes) in files {
                if fs::read(dir.join(name)).map_err(|source| io_error(&dir, source))? != *bytes {
                    return Err(WorkspaceError::JobRecordExecutionMismatch);
                }
            }
            return dir
                .to_str()
                .map(str::to_owned)
                .ok_or(WorkspaceError::JobRecordPathInvalid);
        }
        fs::create_dir_all(&dir).map_err(|source| io_error(&dir, source))?;
        for (name, bytes) in files {
            write_create_only(&dir.join(name), bytes)?;
        }
        let mut ancestor = dir.as_path();
        loop {
            File::open(ancestor)
                .and_then(|file| file.sync_all())
                .map_err(|source| io_error(ancestor, source))?;
            if ancestor == self.root {
                break;
            }
            ancestor = ancestor
                .parent()
                .ok_or(WorkspaceError::JobRecordPathInvalid)?;
        }
        dir.to_str()
            .map(str::to_owned)
            .ok_or(WorkspaceError::JobRecordPathInvalid)
    }

    async fn cleanup_trees_async(
        &self,
        item: &Item,
        lock: tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<(), WorkspaceError> {
        let store = self.clone();
        let item = item.clone();
        tokio::task::spawn_blocking(move || {
            let _lock = lock;
            store.cleanup_trees(&item)
        })
        .await
        .map_err(WorkspaceError::JobRecordWorker)?
    }

    fn item_dir(&self, item: &Item) -> PathBuf {
        self.ticket_dir(&item.ticket_id)
            .join(item.kind.name())
            .join(blake3::hash(item.item_id.as_bytes()).to_hex().as_str())
    }

    fn cleanup_trees(&self, item: &Item) -> Result<(), WorkspaceError> {
        let directory = self.ticket_dir(&item.ticket_id).join("tree");
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(io_error(&directory, error)),
        };
        let keep = self.item_dir(item);
        for entry in entries {
            let entry = entry.map_err(|source| io_error(&directory, source))?;
            if entry.path() != keep {
                remove_directory(&entry.path())?;
            }
        }
        Ok(())
    }

    /// Tombstones and deletes all indexed items, then removes their ticket directory.
    pub(in crate::project::workspace) async fn purge(&self, ticket: &str) -> Result<(), WorkspaceError> {
        let guard = self.guard(ticket);
        let _lock = guard.lock().await;
        let db = open_local_db(&self.root).await?;
        let mut connection = connect_database(&db).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await
            .map_err(db_error)?;
        tx.execute(TOMBSTONE, (ticket,)).await.map_err(db_error)?;
        tx.execute(DELETE_ALL, (ticket,)).await.map_err(db_error)?;
        tx.commit().await.map_err(db_error)?;
        remove_directory(&self.ticket_dir(ticket))
    }
}

fn db_error(error: impl std::error::Error + Send + Sync + 'static) -> WorkspaceError {
    WorkspaceError::JobRecord(Box::new(error))
}

fn io_error(path: &Path, source: std::io::Error) -> WorkspaceError {
    WorkspaceError::WorkspaceIo {
        path: path.to_path_buf(),
        source,
    }
}

fn remove_directory(path: &Path) -> Result<(), WorkspaceError> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(path, error)),
    }
}

fn write_create_only(path: &Path, bytes: &[u8]) -> Result<(), WorkspaceError> {
    let parent = path.parent().ok_or(WorkspaceError::JobRecordPathInvalid)?;
    let temporary = parent.join([".", &uuid::Uuid::new_v4().to_string(), ".tmp"].concat());
    let result = (|| -> std::io::Result<()> {
        let mut file = File::create_new(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        match fs::hard_link(&temporary, path) {
            Ok(()) => (),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                if fs::read(path)? != bytes {
                    return Err(std::io::Error::from(ErrorKind::AlreadyExists));
                }
            }
            Err(error) => return Err(error),
        }
        File::open(parent)?.sync_all()
    })();
    let _ = fs::remove_file(&temporary);
    result.map_err(|source| io_error(path, source))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::{Item, ItemKind, ItemState, PreservedStore};
    use crate::utils::migrations::apply_all_migrations;

    fn item(kind: ItemKind, id: &str) -> Item {
        Item {
            ticket_id: "ticket".into(),
            item_id: id.into(),
            execution_id: (kind != ItemKind::Logs).then(|| id.to_owned()),
            stage_number: (kind != ItemKind::Logs).then_some(1),
            kind,
            state: ItemState::Pending,
            base: None,
            patch_count: None,
            location: None,
            accepted_at: (kind == ItemKind::Tree).then_some(1),
            source: None,
        }
    }

    #[tokio::test]
    async fn retry_absence_and_purge_are_fenced() {
        let dir = TempDir::new().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let store = PreservedStore::new(dir.path());
        let mut patch = item(ItemKind::Patches, "execution");
        store.mark(&patch).await.unwrap();
        patch.state = ItemState::Complete;
        store.stage(&patch, &[("data", b"patch")]).await.unwrap();
        store.stage(&patch, &[("data", b"patch")]).await.unwrap();
        assert!(
            store
                .stage(&patch, &[("data", b"different")])
                .await
                .is_err()
        );
        let mut log = item(ItemKind::Logs, "run");
        log.state = ItemState::Absent("missing".into());
        store.mark(&log).await.unwrap();
        log.state = ItemState::Complete;
        store
            .stage(&log, &[("stdout", b"a"), ("stderr", b"b")])
            .await
            .unwrap();
        assert!(matches!(
            store.list("ticket", None).await.unwrap()[0].state,
            ItemState::Absent(_)
        ));
        store.purge("ticket").await.unwrap();
        store.purge("ticket").await.unwrap();
        assert!(store.list("ticket", None).await.unwrap().is_empty());
        assert!(store.stage(&patch, &[("data", b"patch")]).await.is_err());
        assert!(store.mark(&item(ItemKind::Logs, "other")).await.is_err());
    }

    #[tokio::test]
    async fn tree_order_uses_acceptance_time_and_execution_tie_break() {
        let dir = TempDir::new().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let store = PreservedStore::new(dir.path());
        let mut first = item(ItemKind::Tree, "a");
        first.state = ItemState::Complete;
        store.stage(&first, &[("data", b"first")]).await.unwrap();
        let mut second = item(ItemKind::Tree, "b");
        second.state = ItemState::Complete;
        store.stage(&second, &[("data", b"second")]).await.unwrap();
        store.stage(&first, &[("data", b"first")]).await.unwrap();
        // Even a retry with a later clock must not resurrect a superseded execution.
        first.accepted_at = Some(100);
        store.stage(&first, &[("data", b"first")]).await.unwrap();
        let rows = store.list("ticket", None).await.unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .any(|row| row.item_id == "a" && row.state == ItemState::Absent("superseded".into()))
        );
        assert!(
            rows.iter()
                .any(|row| row.item_id == "b" && row.state == ItemState::Complete)
        );
        assert_eq!(std::fs::read(store.item_dir(&second).join("data")).unwrap(), b"second");
        assert!(!store.item_dir(&first).exists());
    }

    #[tokio::test]
    async fn purge_and_capture_cannot_recreate_a_purged_ticket() {
        let dir = TempDir::new().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let store = PreservedStore::new(dir.path());
        let mut patch = item(ItemKind::Patches, "race");
        patch.state = ItemState::Complete;
        let (capture, purge) = tokio::join!(store.stage(&patch, &[("data", b"patch")]), store.purge("ticket"),);
        purge.unwrap();
        let _ = capture;
        assert!(store.list("ticket", None).await.unwrap().is_empty());
        assert!(!store.ticket_dir("ticket").exists());
        assert!(store.stage(&patch, &[("data", b"patch")]).await.is_err());
    }
}
