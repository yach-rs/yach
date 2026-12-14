use std::error::Error as StdError;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use aves::flow::{FlowExecutionId, FlowId};
use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::utils::database::open_local_db;

use super::hook::YachWorkspaceHook;
use super::{
    LOAD_EXECUTION_ROOT_SQL, ROOT_RECORD_GET_SQL, ROOT_RECORD_SAVE_SQL, ROOT_RECORDS_DELETE_EXECUTION_SQL,
    WorkspaceError, WorkspaceIntent,
};

impl YachWorkspaceHook {
    /// Resolves a borrowed root only through the original execution and its durable intent.
    pub(super) async fn review_root(&self, intent: &WorkspaceIntent) -> Result<PathBuf, WorkspaceError> {
        let parent = intent
            .review_parent
            .as_ref()
            .ok_or(WorkspaceError::RootRecordNotFound)?;
        let original = WorkspaceIntent::load(self.config_dir(), parent.flow_id)
            .await?
            .ok_or(WorkspaceError::RootRecordNotFound)?;
        if original.is_gate_review()
            || original
                .project_id
                .as_ref()
                .is_none_or(|id| id.0 != parent.project_id)
        {
            return Err(WorkspaceError::RootRecordNotFound);
        }
        let root = RootStore::new(self.config_dir())
            .load(&parent.root_id)
            .await?;
        if root.root_id != parent.root_id || root.flow_id != parent.flow_id || root.execution_id != parent.execution_id
        {
            return Err(WorkspaceError::RootRecordNotFound);
        }
        if let Some(scope) = &intent.scope {
            RootStore::ensure_narrower(&root.scope, scope)?;
        }
        let metadata = tokio::fs::symlink_metadata(&root.mount_point)
            .await
            .map_err(|_| WorkspaceError::RootRecordNotFound)?;
        if !metadata.is_dir()
            || tokio::fs::canonicalize(&root.mount_point)
                .await
                .map_err(|_| WorkspaceError::RootRecordNotFound)?
                != root.mount_point
        {
            return Err(WorkspaceError::RootRecordNotFound);
        }
        Ok(root.mount_point)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) enum RootKind {
    FreshCheckout,
    RecordedRoot,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct RootAssemblyRecord {
    pub(crate) root_id: String,
    pub(crate) execution_id: FlowExecutionId,
    pub(crate) flow_id: FlowId,
    pub(crate) kind: RootKind,
    pub(crate) project_root: PathBuf,
    pub(crate) mount_point: PathBuf,
    #[serde(default)]
    pub(crate) managed_parent: Option<PathBuf>,
    pub(crate) commit_id: String,
    pub(crate) scope: Vec<PathBuf>,
    /// Generated branch recorded at takeoff, absent for legacy roots.
    #[serde(default)]
    pub(crate) phase_branch: Option<String>,
}

pub(crate) struct RootStore {
    config_dir: PathBuf,
}

impl RootStore {
    pub(crate) fn new(config_dir: &Path) -> Self {
        Self {
            config_dir: config_dir.to_path_buf(),
        }
    }

    pub(crate) fn record(
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        project_root: &Path,
        mount_point: &Path,
        scope: Option<&[PathBuf]>,
        commit_id: String,
        recorded: bool,
    ) -> Result<RootAssemblyRecord, WorkspaceError> {
        let project_root = std::fs::canonicalize(project_root).map_err(|source| WorkspaceError::JjIo {
            path: project_root.to_path_buf(),
            source,
        })?;
        let mount_point = std::fs::canonicalize(mount_point).map_err(|source| WorkspaceError::JjIo {
            path: mount_point.to_path_buf(),
            source,
        })?;
        let scope = scope.map_or_else(Vec::new, <[PathBuf]>::to_vec);
        WorkspaceIntent::validate_scope(Some(&scope))?;
        Ok(RootAssemblyRecord {
            root_id: Uuid::new_v4().to_string(),
            execution_id,
            flow_id,
            kind: if recorded {
                RootKind::RecordedRoot
            } else {
                RootKind::FreshCheckout
            },
            project_root,
            mount_point,
            managed_parent: None,
            commit_id,
            scope,
            phase_branch: None,
        })
    }

    pub(crate) fn ensure_narrower(recorded: &[PathBuf], requested: &[PathBuf]) -> Result<(), WorkspaceError> {
        WorkspaceIntent::validate_scope(Some(requested))?;
        if (requested.is_empty() && !recorded.is_empty())
            || requested.iter().any(|requested| {
                !recorded.is_empty()
                    && !recorded
                        .iter()
                        .any(|allowed| requested == allowed || requested.starts_with(allowed))
            })
        {
            return Err(WorkspaceError::RootScopeWider);
        }
        Ok(())
    }

    pub(crate) async fn save(&self, record: &RootAssemblyRecord) -> Result<(), WorkspaceError> {
        let db = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&db).await?;
        let json = serde_json::to_string(record).map_err(root_record_error)?;
        let created: i64 = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(root_record_error)?
            .as_millis()
            .try_into()
            .map_err(root_record_error)?;
        let saved = connection
            .execute(
                ROOT_RECORD_SAVE_SQL,
                (
                    record.root_id.as_str(),
                    record.execution_id.to_string(),
                    json.as_str(),
                    created,
                    record.flow_id.to_string(),
                ),
            )
            .await
            .map_err(root_record_error)?;
        if saved == 0 {
            return Err(WorkspaceError::ProjectArchived);
        }
        Ok(())
    }

    pub(crate) async fn load(&self, root_id: &str) -> Result<RootAssemblyRecord, WorkspaceError> {
        let db = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&db).await?;
        let mut rows = connection
            .query(ROOT_RECORD_GET_SQL, (root_id.to_owned(),))
            .await
            .map_err(root_record_error)?;
        let row = rows
            .next()
            .await
            .map_err(root_record_error)?
            .ok_or(WorkspaceError::RootRecordNotFound)?;
        serde_json::from_str(&row.get::<String>(0).map_err(root_record_error)?).map_err(root_record_error)
    }

    /// Finds the recorded root for a specific execution without requiring a landing.
    pub(crate) async fn load_execution(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<Option<RootAssemblyRecord>, WorkspaceError> {
        let db = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&db).await?;
        let mut rows = connection
            .query(LOAD_EXECUTION_ROOT_SQL, (execution_id.to_string(),))
            .await
            .map_err(root_record_error)?;
        let Some(row) = rows.next().await.map_err(root_record_error)? else {
            return Ok(None);
        };
        let root: RootAssemblyRecord =
            serde_json::from_str(&row.get::<String>(0).map_err(root_record_error)?).map_err(root_record_error)?;
        if root.flow_id != flow_id || root.execution_id != execution_id {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        Ok(Some(root))
    }

    pub(crate) async fn release_execution(&self, execution_id: FlowExecutionId) -> Result<(), WorkspaceError> {
        let db = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&db).await?;
        connection
            .execute(ROOT_RECORDS_DELETE_EXECUTION_SQL, (execution_id.to_string(),))
            .await
            .map_err(root_record_error)?;
        Ok(())
    }
}

fn root_record_error(error: impl StdError + Send + Sync + 'static) -> WorkspaceError {
    WorkspaceError::RootRecord(Box::new(error))
}

#[cfg(test)]
mod tests {
    use super::{RootAssemblyRecord, RootKind};
    use aves::flow::{FlowExecutionId, FlowId};
    use uuid::Uuid;

    #[test]
    fn root_phase_branch_round_trips_and_legacy_json_defaults_to_none() {
        let record = RootAssemblyRecord {
            root_id: "root".into(),
            execution_id: FlowExecutionId(Uuid::new_v4()),
            flow_id: FlowId(Uuid::new_v4()),
            kind: RootKind::FreshCheckout,
            project_root: "/project".into(),
            mount_point: "/execution".into(),
            managed_parent: None,
            commit_id: "commit".into(),
            scope: Vec::new(),
            phase_branch: Some("yach/ticket/1".into()),
        };
        let mut json = serde_json::to_value(&record).unwrap();
        assert_eq!(
            serde_json::from_value::<RootAssemblyRecord>(json.clone()).unwrap(),
            record
        );
        json.as_object_mut().unwrap().remove("phase_branch");
        let legacy: RootAssemblyRecord = serde_json::from_value(json).unwrap();
        assert_eq!(legacy.phase_branch, None);
    }
}
