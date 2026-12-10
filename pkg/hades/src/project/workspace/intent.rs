use std::error::Error as StdError;
use std::path::{Component, Path, PathBuf};

use aves::flow::{FlowExecutionId, FlowId};
use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};

use super::WorkspaceError;
use crate::ticket::ProjectId;
use crate::utils::database::open_local_db;

const SAVE_WORKSPACE_INTENT_SQL: &str = include_str!("queries/save_workspace_intent.sql");
const ENSURE_WORKSPACE_INTENT_SQL: &str = include_str!("queries/ensure_workspace_intent.sql");
const LOAD_WORKSPACE_INTENT_SQL: &str = include_str!("queries/load_workspace_intent.sql");
const READ_INTENT_ROOT_SQL: &str = include_str!("queries/read_workspace_intent_project_root.sql");
const REPAIR_INTENT_ROOT_SQL: &str = include_str!("queries/repair_workspace_intent_project_root.sql");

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
        let supplied = std::fs::symlink_metadata(path).map_err(|source| WorkspaceError::WorkspaceIo {
            path: path.to_path_buf(),
            source,
        })?;
        if supplied.file_type().is_symlink() || !supplied.is_dir() {
            return Err(WorkspaceError::ProjectInvalidDirectory {
                path: path.to_path_buf(),
            });
        }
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

/// The Git object store used by an execution workspace.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type)]
pub(crate) enum WorkspaceSource {
    HandedOver(PathBuf),
    TransferStore,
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
    /// A pinned commit previously imported into the Yach-owned transfer store.
    TransferCommit {
        commit_id: String,
    },
    /// The project folder itself: the flow runs there and takeoff, landing and release do nothing.
    UserFolder {
        root: HandedOverProjectRoot,
    },
}

/// The original execution whose workspace is borrowed for gate review.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewParent {
    pub(crate) project_id: String,
    #[schemars(with = "String")]
    pub(crate) flow_id: FlowId,
    #[schemars(with = "String")]
    pub(crate) execution_id: FlowExecutionId,
    pub(crate) root_id: String,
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
    /// Ticket stage, publication, or project task that owns this execution. Absence never means ungated.
    pub(crate) owner: Option<WorkspaceOwner>,
    /// Peer that controls this execution's landing when it is delegated.
    pub(crate) controller: Option<String>,
    pub(crate) review_parent: Option<ReviewParent>,
    /// Generated branch selected for a Git-first execution, absent for legacy intents.
    pub(crate) phase_branch: Option<String>,
}

/// Ownership of one execution, decided when its intent is recorded.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkspaceOwner {
    pub(crate) kind: WorkspaceOwnerKind,
    /// Identifier of the owning stage flow, publication, or task flow.
    pub(crate) reference: String,
}

/// Kind of execution owner. Only publications and project tasks dispatch from the finished hook.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WorkspaceOwnerKind {
    TicketStage,
    Publication,
    ProjectTask,
    GateReview,
    WorkshopTrial,
}

impl WorkspaceOwnerKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::TicketStage => "ticketStage",
            Self::Publication => "publication",
            Self::ProjectTask => "projectTask",
            Self::GateReview => "gateReview",
            Self::WorkshopTrial => "workshopTrial",
        }
    }

    fn from_db(value: &str) -> Result<Self, WorkspaceError> {
        match value {
            "ticketStage" => Ok(Self::TicketStage),
            "publication" => Ok(Self::Publication),
            "projectTask" => Ok(Self::ProjectTask),
            "gateReview" => Ok(Self::GateReview),
            "workshopTrial" => Ok(Self::WorkshopTrial),
            _ => Err(WorkspaceError::ExecutionOwnerInvalid),
        }
    }

    /// Whether the finished hook hands this owner's terminal decision to Project.
    pub(crate) fn lands_from_hook(self) -> bool {
        matches!(self, Self::Publication | Self::ProjectTask)
    }
}

impl WorkspaceIntent {
    fn validate_review_parent(&self) -> Result<(), WorkspaceError> {
        let review = self
            .owner
            .as_ref()
            .is_some_and(|owner| owner.kind == WorkspaceOwnerKind::GateReview);
        match (review, &self.review_parent, &self.source) {
            (true, Some(parent), WorkspaceIntentSource::RecordedRoot { reference })
                if reference == &parent.root_id
                    && self
                        .project_id
                        .as_ref()
                        .is_some_and(|id| id.0 == parent.project_id)
                    && self.flow_id != parent.flow_id =>
            {
                Ok(())
            }
            (false, None, _) => Ok(()),
            _ => Err(WorkspaceError::ExecutionOwnerInvalid),
        }
    }

    /// The project folder a user-workspace flow runs in, untouched by takeoff, landing and release.
    pub(super) fn user_folder(&self) -> Option<PathBuf> {
        match &self.source {
            WorkspaceIntentSource::UserFolder { root } => Some(root.as_path().to_path_buf()),
            _ => None,
        }
    }

    pub(super) fn is_gate_review(&self) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|owner| owner.kind == WorkspaceOwnerKind::GateReview)
    }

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
        Self::persist(config_dir, intent, SAVE_WORKSPACE_INTENT_SQL).await
    }

    /// Creates an intent only when absent, preserving any materialized source.
    pub(crate) async fn ensure(config_dir: &Path, intent: Self) -> Result<(), WorkspaceError> {
        Self::persist(config_dir, intent.clone(), ENSURE_WORKSPACE_INTENT_SQL).await?;
        let retained = Self::load(config_dir, intent.flow_id)
            .await?
            .ok_or(WorkspaceError::IntentNotFound)?;
        if retained.flow_id != intent.flow_id
            || retained.project_id != intent.project_id
            || retained.owner != intent.owner
            || retained.controller != intent.controller
            || retained.review_parent != intent.review_parent
        {
            return Err(WorkspaceError::ExecutionOwnerInvalid);
        }
        Ok(())
    }

    /// Repairs a standing project root without loading or validating the old path.
    pub(crate) async fn repair_project_root(config_dir: &Path, intent: Self) -> Result<(), WorkspaceError> {
        let WorkspaceIntentSource::Project { root } = &intent.source else {
            return Err(WorkspaceError::IntentNotFound);
        };
        let root = root
            .as_path()
            .to_str()
            .ok_or(WorkspaceError::HandedOverPathInvalid)?;
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(READ_INTENT_ROOT_SQL, (intent.flow_id.to_string(),))
            .await
            .map_err(record_error)?;
        let stored = rows
            .next()
            .await
            .map_err(record_error)?
            .map(|row| row.get::<Option<String>>(0))
            .transpose()
            .map_err(record_error)?;
        drop(rows);
        match stored {
            None => Self::ensure(config_dir, intent).await?,
            Some(Some(stored)) if stored != root => {
                connection
                    .execute(REPAIR_INTENT_ROOT_SQL, (intent.flow_id.to_string(), root))
                    .await
                    .map_err(record_error)?;
            }
            Some(_) => {}
        }
        Ok(())
    }

    async fn persist(config_dir: &Path, intent: Self, sql: &str) -> Result<(), WorkspaceError> {
        Self::validate_scope(intent.scope.as_deref())?;
        intent.validate_review_parent()?;
        let review_parent_json = intent
            .review_parent
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(record_error)?;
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
            WorkspaceIntentSource::GitCommit { .. }
            | WorkspaceIntentSource::TransferCommit { .. }
            | WorkspaceIntentSource::UserFolder { .. } => (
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
        let (owner_kind, owner_ref) = intent
            .owner
            .map(|owner| (Some(owner.kind.as_str().to_owned()), Some(owner.reference)))
            .unwrap_or((None, None));
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(
                sql,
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
                    owner_kind,
                    owner_ref,
                    intent.controller,
                    review_parent_json,
                    intent.phase_branch,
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
        let owner_kind: Option<String> = row.get(9).map_err(record_error)?;
        let owner_ref: Option<String> = row.get(10).map_err(record_error)?;
        let controller: Option<String> = row.get(11).map_err(record_error)?;
        let review_parent_json: Option<String> = row.get(12).map_err(record_error)?;
        let phase_branch: Option<String> = row.get(13).map_err(record_error)?;
        let review_parent = review_parent_json
            .map(|json| serde_json::from_str(&json))
            .transpose()
            .map_err(record_error)?;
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
        let owner = match (owner_kind, owner_ref) {
            (Some(kind), Some(reference)) => Some(WorkspaceOwner {
                kind: WorkspaceOwnerKind::from_db(&kind)?,
                reference,
            }),
            (None, None) => None,
            _ => return Err(WorkspaceError::ExecutionOwnerInvalid),
        };
        let intent = Self {
            flow_id,
            project_id: project_id.map(ProjectId),
            source,
            scope,
            agent_identity,
            team,
            cancel_mode: WorkspaceCancelMode::from_db(&cancel_mode)?,
            owner,
            controller,
            review_parent,
            phase_branch,
        };
        intent.validate_review_parent()?;
        Ok(Some(intent))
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

    use super::{
        HandedOverProjectRoot, WorkspaceCancelMode, WorkspaceIntent, WorkspaceIntentSource, WorkspaceOwner,
        WorkspaceOwnerKind,
    };
    use crate::ticket::ProjectId;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

    fn project_intent(flow_id: FlowId, root: HandedOverProjectRoot) -> WorkspaceIntent {
        WorkspaceIntent {
            flow_id,
            project_id: Some(ProjectId("project-1".into())),
            source: WorkspaceIntentSource::Project { root },
            scope: Some(vec!["src".into()]),
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Archive,
            owner: Some(WorkspaceOwner {
                kind: WorkspaceOwnerKind::ProjectTask,
                reference: flow_id.to_string(),
            }),
            controller: Some("controller".into()),
            review_parent: None,
            phase_branch: Some("branch".into()),
        }
    }

    #[tokio::test]
    async fn repair_replaces_missing_root_and_preserves_other_fields() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let old = directory.path().join("old");
        std::fs::create_dir(&old).unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let mut intent = project_intent(flow_id, HandedOverProjectRoot::new(&old).unwrap());
        WorkspaceIntent::save(directory.path(), intent.clone())
            .await
            .unwrap();
        std::fs::remove_dir(&old).unwrap();
        intent.source = WorkspaceIntentSource::Project {
            root: HandedOverProjectRoot::new(directory.path()).unwrap(),
        };
        WorkspaceIntent::repair_project_root(directory.path(), intent.clone())
            .await
            .unwrap();
        assert_eq!(
            WorkspaceIntent::load(directory.path(), flow_id)
                .await
                .unwrap(),
            Some(intent)
        );
    }

    #[tokio::test]
    async fn repair_equal_root_performs_no_update_even_when_missing() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let root = directory.path().join("root");
        std::fs::create_dir(&root).unwrap();
        let intent = project_intent(FlowId(Uuid::new_v4()), HandedOverProjectRoot::new(&root).unwrap());
        WorkspaceIntent::save(directory.path(), intent.clone())
            .await
            .unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection.execute("CREATE TRIGGER reject_intent_update BEFORE UPDATE ON workspace_intents BEGIN SELECT RAISE(FAIL, 'unexpected update'); END", ()).await.unwrap();
        std::fs::remove_dir(&root).unwrap();
        WorkspaceIntent::repair_project_root(directory.path(), intent.clone())
            .await
            .unwrap();
        assert!(
            WorkspaceIntent::load(directory.path(), intent.flow_id)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn repair_creates_absent_intent() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let intent = project_intent(
            FlowId(Uuid::new_v4()),
            HandedOverProjectRoot::new(directory.path()).unwrap(),
        );
        WorkspaceIntent::repair_project_root(directory.path(), intent.clone())
            .await
            .unwrap();
        assert_eq!(
            WorkspaceIntent::load(directory.path(), intent.flow_id)
                .await
                .unwrap(),
            Some(intent)
        );
    }

    #[tokio::test]
    async fn repair_leaves_recorded_root_unchanged() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let intent = project_intent(
            FlowId(Uuid::new_v4()),
            HandedOverProjectRoot::new(directory.path()).unwrap(),
        );
        let mut recorded = intent.clone();
        recorded.source = WorkspaceIntentSource::RecordedRoot {
            reference: "recorded".into(),
        };
        WorkspaceIntent::save(directory.path(), recorded.clone())
            .await
            .unwrap();
        WorkspaceIntent::repair_project_root(directory.path(), intent)
            .await
            .unwrap();
        assert_eq!(
            WorkspaceIntent::load(directory.path(), recorded.flow_id)
                .await
                .unwrap(),
            Some(recorded)
        );
    }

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
            owner: None,
            controller: None,
            review_parent: None,
            phase_branch: None,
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
        assert_eq!(legacy.phase_branch, None);
        assert_eq!(
            legacy.source,
            WorkspaceIntentSource::RecordedRoot {
                reference: "root-legacy".into()
            }
        );
    }

    #[tokio::test]
    async fn phase_branch_round_trips_through_intent_storage() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let intent = WorkspaceIntent {
            flow_id,
            project_id: None,
            source: WorkspaceIntentSource::RecordedRoot {
                reference: "root".into(),
            },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Discard,
            owner: None,
            controller: None,
            review_parent: None,
            phase_branch: Some("yach/ticket/1".into()),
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
    }

    #[tokio::test]
    async fn owner_and_controller_round_trip() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let intent = WorkspaceIntent {
            flow_id,
            project_id: Some(ProjectId("project-1".into())),
            source: WorkspaceIntentSource::RecordedRoot {
                reference: "root-owned".into(),
            },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Discard,
            owner: Some(WorkspaceOwner {
                kind: WorkspaceOwnerKind::Publication,
                reference: "publish-1".into(),
            }),
            controller: Some("peer-1".into()),
            review_parent: None,
            phase_branch: None,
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
    }

    #[tokio::test]
    async fn transfer_store_intent_round_trips_without_a_local_root() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let intent = WorkspaceIntent {
            flow_id,
            project_id: Some(ProjectId("remote-project".into())),
            source: WorkspaceIntentSource::TransferCommit {
                commit_id: "0123456789012345678901234567890123456789".into(),
            },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Discard,
            owner: None,
            controller: None,
            review_parent: None,
            phase_branch: None,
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
    }
}
