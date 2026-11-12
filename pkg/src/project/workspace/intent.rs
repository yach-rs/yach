use std::error::Error as StdError;
use std::path::{Component, Path, PathBuf};

use aves::flow::{FlowExecutionId, FlowId};
use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};

use super::WorkspaceError;
use crate::ticket::ProjectId;
use crate::utils::database::open_local_db;

const SAVE_WORKSPACE_INTENT_SQL: &str = include_str!("queries/save_workspace_intent.sql");
const LOAD_WORKSPACE_INTENT_SQL: &str = include_str!("queries/load_workspace_intent.sql");

/// Landing policy for an aborted execution with a workspace intent.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WorkspaceCancelMode {
    #[default]
    Discard,
    Archive,
}

/// Provider and agent configured for the composed one-node Flow.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkspaceAgentIdentity {
    pub(crate) provider: String,
    pub(crate) agent: String,
}

/// A project path explicitly handed to Yach by its caller (for example, from a folder picker).
/// Construction canonicalizes only this supplied path; it does not discover other project paths.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HandedOverProjectRoot(PathBuf);

impl HandedOverProjectRoot {
    pub(crate) fn as_path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn new(path: &Path) -> Result<Self, WorkspaceError> {
        let canonical = std::fs::canonicalize(path).map_err(|source| WorkspaceError::WorkspaceIo {
            path: path.to_path_buf(),
            source,
        })?;
        let metadata = std::fs::symlink_metadata(&canonical).map_err(|source| WorkspaceError::WorkspaceIo {
            path: canonical.clone(),
            source,
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(WorkspaceError::ProjectInvalidDirectory {
                path: path.to_path_buf(),
            });
        }
        if canonical.to_str().is_none() {
            return Err(WorkspaceError::HandedOverPathInvalid);
        }
        Ok(Self(canonical))
    }
}

/// Workspace source persisted for one Flow identity.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WorkspaceIntentSource {
    Project {
        root: HandedOverProjectRoot,
    },
    RecordedRoot {
        reference: String,
    },
    /// Start from the actual work recorded by a prior landing.
    RecordedLanding {
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    /// Start from an explicitly resolved commit in the handed-over repository.
    GitCommit {
        root: HandedOverProjectRoot,
        commit_id: String,
    },
}

/// Durable workspace intent selected for a Flow.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct WorkspaceIntent {
    pub(crate) flow_id: FlowId,
    pub(crate) project_id: Option<ProjectId>,
    pub(crate) source: WorkspaceIntentSource,
    pub(crate) scope: Option<Vec<PathBuf>>,
    pub(crate) agent_identity: Option<WorkspaceAgentIdentity>,
    /// Team whose agent and skill assets takeoff writes into the execution root; `agent` is the leader id.
    pub(crate) team: Option<WorkspaceAgentIdentity>,
    pub(crate) cancel_mode: WorkspaceCancelMode,
}

impl WorkspaceIntent {
    pub(crate) fn validate_scope(scope: Option<&[PathBuf]>) -> Result<(), WorkspaceError> {
        if let Some(scope) = scope {
            for path in scope {
                if path.as_os_str().is_empty()
                    || path
                        .components()
                        .any(|component| !matches!(component, Component::Normal(_)))
                {
                    return Err(WorkspaceError::ScopeEscapesProject { path: path.clone() });
                }
            }
        }
        Ok(())
    }

    /// Persists caller-selected input. Scope entries must be nonempty relative paths.
    pub(crate) async fn save(config_dir: &Path, intent: Self) -> Result<(), WorkspaceError> {
        Self::validate_scope(intent.scope.as_deref())?;
        let (project_root, recorded_root_ref) = match &intent.source {
            WorkspaceIntentSource::Project { root } => (
                Some(
                    root.0
                        .to_str()
                        .ok_or(WorkspaceError::HandedOverPathInvalid)?
                        .to_owned(),
                ),
                None,
            ),
            WorkspaceIntentSource::RecordedRoot { reference } => (None, Some(reference.clone())),
            WorkspaceIntentSource::RecordedLanding { .. } => (
                None,
                Some(
                    serde_json::to_string(&intent.source)
                        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?,
                ),
            ),
            WorkspaceIntentSource::GitCommit { .. } => (
                None,
                Some(
                    serde_json::to_string(&intent.source)
                        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?,
                ),
            ),
        };
        let scope_json = intent
            .scope
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        let (provider, agent) = intent
            .agent_identity
            .map(|identity| (Some(identity.provider), Some(identity.agent)))
            .unwrap_or((None, None));
        let (team_provider, team_leader) = intent
            .team
            .map(|identity| (Some(identity.provider), Some(identity.agent)))
            .unwrap_or((None, None));
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(
                SAVE_WORKSPACE_INTENT_SQL,
                (
                    intent.flow_id.to_string(),
                    project_root,
                    scope_json,
                    recorded_root_ref,
                    provider,
                    agent,
                    intent.cancel_mode.as_str(),
                    intent.project_id.map(|id| id.0),
                    team_provider,
                    team_leader,
                ),
            )
            .await
            .map_err(record_error)?;
        Ok(())
    }

    /// Reads a Flow's workspace intent; absence is an explicit no-intent result.
    pub(crate) async fn load(config_dir: &Path, flow_id: FlowId) -> Result<Option<Self>, WorkspaceError> {
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LOAD_WORKSPACE_INTENT_SQL, (flow_id.to_string(),))
            .await
            .map_err(record_error)?;
        let Some(row) = rows.next().await.map_err(record_error)? else {
            return Ok(None);
        };
        let project_root: Option<String> = row.get(0).map_err(record_error)?;
        let scope_json: Option<String> = row.get(1).map_err(record_error)?;
        let recorded_root_ref: Option<String> = row.get(2).map_err(record_error)?;
        let provider: Option<String> = row.get(3).map_err(record_error)?;
        let agent: Option<String> = row.get(4).map_err(record_error)?;
        let cancel_mode: String = row.get(5).map_err(record_error)?;
        let project_id: Option<String> = row.get(6).map_err(record_error)?;
        let team_provider: Option<String> = row.get(7).map_err(record_error)?;
        let team_leader: Option<String> = row.get(8).map_err(record_error)?;
        let source = match (project_root, recorded_root_ref) {
            (Some(path), None) => WorkspaceIntentSource::Project {
                root: HandedOverProjectRoot::new(Path::new(&path))?,
            },
            (None, Some(reference)) if reference.starts_with('{') => {
                serde_json::from_str(&reference).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
            }
            (None, Some(reference)) => WorkspaceIntentSource::RecordedRoot { reference },
            _ => return Err(WorkspaceError::IntentNotFound),
        };
        let scope: Option<Vec<PathBuf>> = scope_json
            .map(|json| serde_json::from_str(&json))
            .transpose()
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        Self::validate_scope(scope.as_deref())?;
        let agent_identity = match (provider, agent) {
            (Some(provider), Some(agent)) => Some(WorkspaceAgentIdentity { provider, agent }),
            (None, None) => None,
            _ => {
                return Err(WorkspaceError::AgentIdentityIncomplete);
            }
        };
        let team = match (team_provider, team_leader) {
            (Some(provider), Some(agent)) => Some(WorkspaceAgentIdentity { provider, agent }),
            (None, None) => None,
            _ => return Err(WorkspaceError::AgentIdentityIncomplete),
        };
        Ok(Some(Self {
            flow_id,
            project_id: project_id.map(ProjectId),
            source,
            scope,
            agent_identity,
            team,
            cancel_mode: WorkspaceCancelMode::from_db(&cancel_mode)?,
        }))
    }
}

impl WorkspaceCancelMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Discard => "discard",
            Self::Archive => "archive",
        }
    }

    fn from_db(value: &str) -> Result<Self, WorkspaceError> {
        match value {
            "discard" => Ok(Self::Discard),
            "archive" => Ok(Self::Archive),
            _ => Err(WorkspaceError::IntentNotFound),
        }
    }
}

fn record_error(error: impl StdError + Send + Sync + 'static) -> WorkspaceError {
    WorkspaceError::RootRecord(Box::new(error))
}

#[cfg(test)]
mod tests {
    use aves::flow::FlowId;
    use aves::utils::database::connect_database;
    use tempfile::tempdir;
    use uuid::Uuid;

    use super::{WorkspaceCancelMode, WorkspaceIntent, WorkspaceIntentSource};
    use crate::ticket::ProjectId;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

    #[tokio::test]
    async fn project_identity_round_trips_without_inferring_legacy_identity() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let intent = WorkspaceIntent {
            flow_id,
            project_id: Some(ProjectId("project-1".into())),
            source: WorkspaceIntentSource::RecordedRoot {
                reference: "root-1".into(),
            },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Discard,
        };
        WorkspaceIntent::save(directory.path(), intent.clone())
            .await
            .unwrap();
        assert_eq!(
            WorkspaceIntent::load(directory.path(), flow_id)
                .await
                .unwrap(),
            Some(intent)
        );

        let legacy_flow = FlowId(Uuid::new_v4());
        let database = open_local_db(directory.path()).await.unwrap();
        connect_database(&database)
            .await
            .unwrap()
            .execute(
                "INSERT INTO workspace_intents (flow_id, recorded_root_ref) VALUES (?1, ?2)",
                (legacy_flow.to_string(), "root-legacy"),
            )
            .await
            .unwrap();
        let legacy = WorkspaceIntent::load(directory.path(), legacy_flow)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(legacy.project_id, None);
        assert_eq!(
            legacy.source,
            WorkspaceIntentSource::RecordedRoot {
                reference: "root-legacy".into()
            }
        );
    }
}
