//! Persistent, immutable permission-set revisions and explicit assignments.

use std::collections::HashSet;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use turso::{Connection, Row, transaction::TransactionBehavior};
use uuid::Uuid;

const CREATE_DEFINITION: &str = include_str!("queries/permission_create_definition.sql");
const INSERT_VERSION: &str = include_str!("queries/permission_insert_version.sql");
const CURRENT_REVISION: &str = include_str!("queries/permission_current_revision.sql");
const LIST_DEFINITIONS: &str = include_str!("queries/permission_list_definitions.sql");
const LIST_VERSIONS: &str = include_str!("queries/permission_list_versions.sql");
const INSERT_ASSIGNMENT: &str = include_str!("queries/permission_insert_assignment.sql");
const DELETE_ASSIGNMENT: &str = include_str!("queries/permission_delete_assignment.sql");
const SET_APPROVED_REVISION: &str = include_str!("queries/permission_set_approved_revision.sql");
const LIST_ASSIGNMENTS: &str = include_str!("queries/permission_list_assignments.sql");
const LIST_ALL_ASSIGNMENTS: &str = include_str!("queries/permission_list_all_assignments.sql");
const LIST_AGENT_PROJECTS: &str = include_str!("queries/permission_list_agent_projects.sql");
const SET_POSITION: &str = include_str!("queries/permission_set_position.sql");
const RENAME_DEFINITION: &str = include_str!("queries/permission_rename_definition.sql");
const ASSIGNMENT_COUNT: &str = include_str!("queries/permission_set_assignment_count.sql");
const DELETE_VERSIONS: &str = include_str!("queries/permission_delete_versions.sql");
const DELETE_DEFINITION: &str = include_str!("queries/permission_delete_definition.sql");

#[derive(Debug, thiserror::Error)]
pub(super) enum PermissionError {
    /// The permission definition does not exist.
    #[error("{self:?}")]
    SetNotFound,
    /// The expected definition revision is stale.
    #[error("{self:?}")]
    StaleRevision,
    /// A definition's harness cannot be changed.
    #[error("{self:?}")]
    HarnessImmutable,
    /// The assignment and definition target different harnesses.
    #[error("{self:?}")]
    HarnessMismatch,
    /// The assignment does not exist.
    #[error("{self:?}")]
    AssignmentNotFound,
    /// Reordering must cover exactly one complete target and harness scope.
    #[error("{self:?}")]
    ReorderScopeMismatch,
    /// The revision does not belong to the assigned definition.
    #[error("{self:?}")]
    VersionNotInLineage,
    /// The revision does not advance the approved pin.
    #[error("{self:?}")]
    VersionNotNewer,
    /// A set still assigned to a team or agent cannot be removed.
    #[error("{self:?}")]
    SetAssigned,
    /// An assignment's approved revision is missing.
    #[error("{self:?}")]
    MissingApprovedRevision,
    /// The stored or supplied permission data is invalid.
    #[error("{self:?}")]
    InvalidData,
    /// A database operation failed.
    #[error(transparent)]
    Database(#[from] turso::Error),
    /// JSON encoding or decoding failed.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// An immutable saved revision of a harness-native policy, not necessarily approved for use.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PermissionVersion {
    pub revision: i64,
    pub payload: Value,
    pub created_at: i64,
}

/// A named policy for one immutable harness identity and its saved revision history.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PermissionDefinition {
    pub id: String,
    pub name: String,
    pub harness: String,
    pub created_at: i64,
    pub versions: Vec<PermissionVersion>,
}

/// The team or agent scope of an assignment; its harness is specified separately.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(tag = "level", rename_all = "snake_case")]
pub enum PermissionTarget {
    /// A team on its installed harness.
    Team { team_id: String },
    /// An agent across projects on the selected harness.
    AgentGlobal { agent_id: String },
    /// An agent in one project on the selected harness.
    AgentProject { agent_id: String, project_id: String },
}

impl PermissionTarget {
    fn fields(&self) -> (&str, Option<&str>, Option<&str>, Option<&str>) {
        match self {
            Self::Team { team_id } => ("team", Some(team_id), None, None),
            Self::AgentGlobal { agent_id } => ("agent_global", None, Some(agent_id), None),
            Self::AgentProject { agent_id, project_id } => ("agent_project", None, Some(agent_id), Some(project_id)),
        }
    }
}

/// A target and harness assignment pinned to an approved definition revision.
/// Saving a later revision does not move this pin.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PermissionAssignment {
    pub id: String,
    pub target: PermissionTarget,
    pub harness: String,
    pub set_id: String,
    pub approved_revision: i64,
    pub position: i64,
    pub created_at: i64,
}

/// Create the definition and its first version atomically.
pub(super) async fn create_definition(
    connection: &mut Connection,
    name: &str,
    harness: &str,
    payload: &Value,
) -> Result<String, PermissionError> {
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let id = Uuid::new_v4().to_string();
    let now = Utc::now().timestamp();
    if tx
        .execute(CREATE_DEFINITION, (id.as_str(), name, harness, now))
        .await?
        != 1
    {
        return Err(PermissionError::InvalidData);
    }
    save_version_in_transaction(&tx, &id, payload, 0).await?;
    tx.commit().await?;
    Ok(id)
}

/// Append a revision only if the caller has observed the current revision.
pub(super) async fn save_version(
    connection: &mut Connection,
    id: &str,
    payload: &Value,
    expected_revision: i64,
) -> Result<i64, PermissionError> {
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let revision = save_version_in_transaction(&tx, id, payload, expected_revision).await?;
    tx.commit().await?;
    Ok(revision)
}

async fn save_version_in_transaction(
    connection: &Connection,
    id: &str,
    payload: &Value,
    expected_revision: i64,
) -> Result<i64, PermissionError> {
    let (_, current) = current_revision(connection, id).await?;
    if current != expected_revision {
        return Err(PermissionError::StaleRevision);
    }
    let next = current.checked_add(1).ok_or(PermissionError::InvalidData)?;
    if connection
        .execute(
            INSERT_VERSION,
            (id, next, serde_json::to_string(payload)?, Utc::now().timestamp()),
        )
        .await?
        != 1
    {
        return Err(PermissionError::StaleRevision);
    }
    Ok(next)
}

async fn current_revision(connection: &Connection, id: &str) -> Result<(String, i64), PermissionError> {
    let mut rows = connection.query(CURRENT_REVISION, (id,)).await?;
    let row = rows.next().await?.ok_or(PermissionError::SetNotFound)?;
    Ok((row.get(0)?, row.get(1)?))
}

pub(super) async fn list_definitions(connection: &Connection) -> Result<Vec<PermissionDefinition>, PermissionError> {
    let mut rows = connection.query(LIST_DEFINITIONS, ()).await?;
    let mut definitions = Vec::new();
    while let Some(row) = rows.next().await? {
        definitions.push(PermissionDefinition {
            id: row.get(0)?,
            name: row.get(1)?,
            harness: row.get(2)?,
            created_at: row.get(3)?,
            versions: Vec::new(),
        });
    }
    drop(rows);
    for definition in &mut definitions {
        let mut rows = connection
            .query(LIST_VERSIONS, (definition.id.as_str(),))
            .await?;
        while let Some(row) = rows.next().await? {
            definition.versions.push(PermissionVersion {
                revision: row.get(0)?,
                payload: serde_json::from_str(&row.get::<String>(1)?)?,
                created_at: row.get(2)?,
            });
        }
    }
    Ok(definitions)
}

/// Rename a definition; its harness and revisions are unchanged.
pub(super) async fn rename_definition(connection: &Connection, id: &str, name: &str) -> Result<(), PermissionError> {
    if name.trim().is_empty() {
        return Err(PermissionError::InvalidData);
    }
    if connection
        .execute(RENAME_DEFINITION, (id, name.trim()))
        .await?
        != 1
    {
        return Err(PermissionError::SetNotFound);
    }
    Ok(())
}

/// Remove an unassigned definition with its revisions; an assigned set is refused.
pub(super) async fn delete_definition(connection: &mut Connection, id: &str) -> Result<(), PermissionError> {
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let mut rows = tx.query(ASSIGNMENT_COUNT, (id,)).await?;
    let assigned: i64 = rows
        .next()
        .await?
        .ok_or(PermissionError::InvalidData)?
        .get(0)?;
    drop(rows);
    if assigned > 0 {
        tx.rollback().await?;
        return Err(PermissionError::SetAssigned);
    }
    tx.execute(DELETE_VERSIONS, (id,)).await?;
    if tx.execute(DELETE_DEFINITION, (id,)).await? != 1 {
        tx.rollback().await?;
        return Err(PermissionError::SetNotFound);
    }
    tx.commit().await?;
    Ok(())
}

pub(super) async fn insert_assignment(
    connection: &mut Connection,
    assignment: &PermissionAssignment,
) -> Result<(), PermissionError> {
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let (harness, _) = current_revision(&tx, &assignment.set_id).await?;
    if harness != assignment.harness {
        return Err(PermissionError::HarnessMismatch);
    }
    let mut rows = tx
        .query(LIST_VERSIONS, (assignment.set_id.as_str(),))
        .await?;
    let mut found = false;
    while let Some(row) = rows.next().await? {
        if row.get::<i64>(0)? == assignment.approved_revision {
            found = true;
            break;
        }
    }
    drop(rows);
    if !found {
        return Err(PermissionError::VersionNotInLineage);
    }
    let (level, team, agent, project) = assignment.target.fields();
    if tx
        .execute(
            INSERT_ASSIGNMENT,
            turso::params![
                assignment.id.as_str(),
                level,
                team,
                agent,
                project,
                assignment.harness.as_str(),
                assignment.set_id.as_str(),
                assignment.approved_revision,
                assignment.position,
                assignment.created_at
            ],
        )
        .await?
        != 1
    {
        return Err(PermissionError::InvalidData);
    }
    tx.commit().await?;
    Ok(())
}

pub(super) async fn delete_assignment(connection: &Connection, id: &str) -> Result<(), PermissionError> {
    if connection.execute(DELETE_ASSIGNMENT, (id,)).await? != 1 {
        return Err(PermissionError::AssignmentNotFound);
    }
    Ok(())
}

/// Replace the complete ordering of one assignment scope atomically.
pub(super) async fn reorder_assignments(connection: &mut Connection, ids: &[String]) -> Result<(), PermissionError> {
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let result = reorder_in_transaction(&tx, ids).await;
    match result {
        Ok(()) => tx.commit().await?,
        Err(error) => {
            tx.rollback().await?;
            return Err(error);
        }
    }
    Ok(())
}

async fn reorder_in_transaction(tx: &Connection, ids: &[String]) -> Result<(), PermissionError> {
    let all = list_all_assignments(tx).await?;
    let selected = ids
        .iter()
        .map(|id| {
            all.iter()
                .find(|assignment| &assignment.id == id)
                .ok_or(PermissionError::AssignmentNotFound)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let first = selected
        .first()
        .ok_or(PermissionError::ReorderScopeMismatch)?;
    let unique: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let scope = all
        .iter()
        .filter(|assignment| assignment.target == first.target && assignment.harness == first.harness);
    if unique.len() != ids.len()
        || selected
            .iter()
            .any(|assignment| assignment.target != first.target || assignment.harness != first.harness)
        || scope.count() != ids.len()
    {
        return Err(PermissionError::ReorderScopeMismatch);
    }
    for (index, id) in ids.iter().enumerate() {
        let position = i64::try_from(index).map_err(|_| PermissionError::InvalidData)?;
        if tx.execute(SET_POSITION, (position, id.as_str())).await? != 1 {
            return Err(PermissionError::AssignmentNotFound);
        }
    }
    Ok(())
}

pub(super) async fn set_approved_revision(
    connection: &mut Connection,
    id: &str,
    revision: i64,
) -> Result<(), PermissionError> {
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    if tx.execute(SET_APPROVED_REVISION, (id, revision)).await? != 1 {
        let mut rows = tx
            .query(
                LIST_ASSIGNMENTS,
                ("", None::<&str>, None::<&str>, None::<&str>, "", Some(id)),
            )
            .await?;
        return if rows.next().await?.is_some() {
            Err(PermissionError::VersionNotInLineage)
        } else {
            Err(PermissionError::AssignmentNotFound)
        };
    }
    tx.commit().await?;
    Ok(())
}

pub(super) async fn list_assignments(
    connection: &Connection,
    target: &PermissionTarget,
    harness: &str,
) -> Result<Vec<PermissionAssignment>, PermissionError> {
    let (level, team, agent, project) = target.fields();
    let mut rows = connection
        .query(LIST_ASSIGNMENTS, (level, team, agent, project, harness, None::<&str>))
        .await?;
    let mut assignments = Vec::new();
    while let Some(row) = rows.next().await? {
        assignments.push(read_assignment(&row)?);
    }
    Ok(assignments)
}

pub(super) async fn list_all_assignments(
    connection: &Connection,
) -> Result<Vec<PermissionAssignment>, PermissionError> {
    let mut rows = connection.query(LIST_ALL_ASSIGNMENTS, ()).await?;
    let mut assignments = Vec::new();
    while let Some(row) = rows.next().await? {
        assignments.push(read_assignment(&row)?);
    }
    Ok(assignments)
}

pub(super) async fn list_agent_projects(
    connection: &Connection,
    agent: &str,
    harness: &str,
) -> Result<Vec<PermissionAssignment>, PermissionError> {
    let mut rows = connection
        .query(LIST_AGENT_PROJECTS, (agent, harness))
        .await?;
    let mut assignments = Vec::new();
    while let Some(row) = rows.next().await? {
        assignments.push(read_assignment(&row)?);
    }
    Ok(assignments)
}

fn read_assignment(row: &Row) -> Result<PermissionAssignment, PermissionError> {
    let level: String = row.get(1)?;
    let team: Option<String> = row.get(2)?;
    let agent: Option<String> = row.get(3)?;
    let project: Option<String> = row.get(4)?;
    let target = match (level.as_str(), team, agent, project) {
        ("team", Some(team_id), None, None) => PermissionTarget::Team { team_id },
        ("agent_global", None, Some(agent_id), None) => PermissionTarget::AgentGlobal { agent_id },
        ("agent_project", None, Some(agent_id), Some(project_id)) => {
            PermissionTarget::AgentProject { agent_id, project_id }
        }
        _ => return Err(PermissionError::InvalidData),
    };
    Ok(PermissionAssignment {
        id: row.get(0)?,
        target,
        harness: row.get(5)?,
        set_id: row.get(6)?,
        approved_revision: row.get(7)?,
        position: row.get(8)?,
        created_at: row.get(9)?,
    })
}
