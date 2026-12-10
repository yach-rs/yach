//! Permission-set persistence and pinned resolution.

use std::path::Path;

use aves::utils::database::connect_database;
use chrono::Utc;
use corv::{PolicyEntry, PolicyLevel};
use serde::{Deserialize, Serialize};
use turso::Connection;
use uuid::Uuid;

use super::actor::Actor;
use super::messages::{WorkshopRequestPayload as Request, WorkshopResponse};
use super::permission_store::{self, PermissionAssignment, PermissionDefinition, PermissionError, PermissionTarget};
use super::types::WorkshopError;
use crate::utils::database::open_local_db;

/// Project policy without a root; the caller resolves authorized roots.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PermissionProjectResolution {
    pub project_id: String,
    pub entries: Vec<PolicyEntry>,
}

/// The three policy destinations for one member.
pub(super) struct PermissionMemberResolution {
    pub workspace_entries: Vec<PolicyEntry>,
    pub project_targets: Vec<PermissionProjectResolution>,
    pub report_entries: Vec<PolicyEntry>,
}

async fn entries(
    definitions: &[PermissionDefinition],
    assignments: Vec<PermissionAssignment>,
    harness: &str,
) -> Result<Vec<PolicyEntry>, PermissionError> {
    let mut result = Vec::new();
    for assignment in assignments {
        let definition = definitions
            .iter()
            .find(|item| item.id == assignment.set_id)
            .ok_or(PermissionError::MissingApprovedRevision)?;
        if definition.harness != harness {
            continue;
        }
        let version = definition
            .versions
            .iter()
            .find(|version| version.revision == assignment.approved_revision)
            .ok_or(PermissionError::MissingApprovedRevision)?;
        let (level, project_id) = match assignment.target {
            PermissionTarget::Team { .. } => (PolicyLevel::Team, None),
            PermissionTarget::AgentGlobal { .. } => (PolicyLevel::AgentGlobal, None),
            PermissionTarget::AgentProject { project_id, .. } => (PolicyLevel::AgentProject, Some(project_id)),
        };
        result.push(PolicyEntry {
            set_id: definition.id.clone(),
            set_name: definition.name.clone(),
            revision: version.revision,
            level,
            project_id,
            payload: version.payload.clone(),
        });
    }
    Ok(result)
}

async fn resolve_on(
    connection: &Connection,
    harness: &str,
    team: Option<&str>,
    agent: Option<&str>,
    project: Option<&str>,
    project_only: bool,
) -> Result<PermissionMemberResolution, PermissionError> {
    let definitions = permission_store::list_definitions(connection).await?;
    let report_entries = match team {
        Some(team_id) => {
            entries(
                &definitions,
                permission_store::list_assignments(
                    connection,
                    &PermissionTarget::Team {
                        team_id: team_id.to_owned(),
                    },
                    harness,
                )
                .await?,
                harness,
            )
            .await?
        }
        None => Vec::new(),
    };
    let Some(agent_id) = agent else {
        return Ok(PermissionMemberResolution {
            workspace_entries: Vec::new(),
            project_targets: Vec::new(),
            report_entries,
        });
    };
    let workspace_entries = entries(
        &definitions,
        permission_store::list_assignments(
            connection,
            &PermissionTarget::AgentGlobal {
                agent_id: agent_id.to_owned(),
            },
            harness,
        )
        .await?,
        harness,
    )
    .await?;
    let assignments = permission_store::list_agent_projects(connection, agent_id, harness).await?;
    let mut project_ids: Vec<String> = if project_only {
        Vec::new()
    } else {
        assignments
            .iter()
            .filter_map(|assignment| match &assignment.target {
                PermissionTarget::AgentProject { project_id, .. } => Some(project_id.clone()),
                _ => None,
            })
            .collect()
    };
    if let Some(project_id) = project {
        project_ids.push(project_id.to_owned());
    }
    project_ids.sort();
    project_ids.dedup();
    let mut project_targets = Vec::new();
    for project_id in project_ids {
        let selected = assignments.iter().filter(|assignment| matches!(&assignment.target, PermissionTarget::AgentProject { project_id: id, .. } if id == &project_id)).cloned().collect();
        let mut combined = workspace_entries.clone();
        combined.extend(entries(&definitions, selected, harness).await?);
        project_targets.push(PermissionProjectResolution {
            project_id,
            entries: combined,
        });
    }
    Ok(PermissionMemberResolution {
        workspace_entries,
        project_targets,
        report_entries,
    })
}

/// Resolve one member for the policy port without determining project roots.
pub(super) async fn resolve_member_permissions(
    data_dir: &Path,
    harness: &str,
    team: &str,
    agent: &str,
    project: Option<&str>,
) -> Result<PermissionMemberResolution, WorkshopError> {
    let database = open_local_db(data_dir).await?;
    let connection = connect_database(&database).await?;
    Ok(resolve_on(
        &connection,
        harness,
        Some(team),
        Some(agent),
        project,
        project.is_some(),
    )
    .await?)
}

impl Actor {
    pub(super) async fn permission_request(&self, payload: Request) -> Result<WorkshopResponse, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let response = match payload {
            Request::CreateWorkshopPermissionSet { name, harness, payload } => {
                let set_id = permission_store::create_definition(&mut connection, &name, &harness, &payload).await?;
                WorkshopResponse::PermissionSetCreated { set_id }
            }
            Request::SaveWorkshopPermissionSetVersion {
                set_id,
                payload,
                expected_revision,
                harness,
            } => {
                let definitions = permission_store::list_definitions(&connection).await?;
                let definition = definitions
                    .iter()
                    .find(|definition| definition.id == set_id)
                    .ok_or(PermissionError::SetNotFound)?;
                if harness
                    .as_ref()
                    .is_some_and(|harness| harness != &definition.harness)
                {
                    return Err(PermissionError::HarnessImmutable.into());
                }
                let revision =
                    permission_store::save_version(&mut connection, &set_id, &payload, expected_revision).await?;
                WorkshopResponse::PermissionVersionSaved { revision }
            }
            Request::RenameWorkshopPermissionSet { set_id, name } => {
                permission_store::rename_definition(&connection, &set_id, &name).await?;
                WorkshopResponse::PermissionSetRenamed { set_id }
            }
            Request::DeleteWorkshopPermissionSet { set_id } => {
                permission_store::delete_definition(&mut connection, &set_id).await?;
                WorkshopResponse::PermissionSetDeleted { set_id }
            }
            Request::ListWorkshopPermissionSets {} => {
                return Ok(WorkshopResponse::PermissionSetsListed {
                    definitions: permission_store::list_definitions(&connection).await?,
                    assignments: permission_store::list_all_assignments(&connection).await?,
                });
            }
            Request::ResolveWorkshopPermissionTarget {
                harness,
                team_id,
                agent_id,
                project_id,
            } => {
                let resolved = resolve_on(
                    &connection,
                    &harness,
                    team_id.as_deref(),
                    agent_id.as_deref(),
                    project_id.as_deref(),
                    false,
                )
                .await?;
                let mut result = resolved.report_entries.clone();
                if let Some(project) = project_id.as_ref() {
                    if let Some(target) = resolved
                        .project_targets
                        .iter()
                        .find(|target| &target.project_id == project)
                    {
                        result.extend(target.entries.clone());
                    }
                } else {
                    result.extend(resolved.workspace_entries.clone());
                }
                return Ok(WorkshopResponse::PermissionTargetResolved {
                    entries: result,
                    workspace_entries: resolved.workspace_entries,
                    project_targets: resolved.project_targets,
                    report_entries: resolved.report_entries,
                });
            }
            Request::AttachWorkshopPermissionSet {
                target,
                harness,
                set_id,
                revision,
                position,
            } => {
                let assignment = PermissionAssignment {
                    id: Uuid::new_v4().to_string(),
                    target,
                    harness,
                    set_id,
                    approved_revision: revision,
                    position,
                    created_at: Utc::now().timestamp(),
                };
                permission_store::insert_assignment(&mut connection, &assignment).await?;
                WorkshopResponse::PermissionSetAttached { assignment }
            }
            Request::DetachWorkshopPermissionSet { assignment_id } => {
                permission_store::delete_assignment(&connection, &assignment_id).await?;
                WorkshopResponse::PermissionSetDetached { assignment_id }
            }
            Request::ApplyWorkshopPermissionVersion {
                assignment_id,
                revision,
            } => {
                let assignments = permission_store::list_all_assignments(&connection).await?;
                let assignment = assignments
                    .iter()
                    .find(|assignment| assignment.id == assignment_id)
                    .ok_or(PermissionError::AssignmentNotFound)?;
                if revision <= assignment.approved_revision {
                    return Err(PermissionError::VersionNotNewer.into());
                }
                permission_store::set_approved_revision(&mut connection, &assignment_id, revision).await?;
                WorkshopResponse::PermissionVersionApplied {
                    assignment_id,
                    revision,
                }
            }
            Request::ReorderWorkshopPermissionAssignments { assignment_ids } => {
                permission_store::reorder_assignments(&mut connection, &assignment_ids).await?;
                WorkshopResponse::PermissionAssignmentsReordered { assignment_ids }
            }
            _ => return Err(WorkshopError::InvalidInput),
        };
        let _ = self
            .broadcasts
            .send(WorkshopResponse::PermissionsChanged)
            .await;
        Ok(response)
    }
}
