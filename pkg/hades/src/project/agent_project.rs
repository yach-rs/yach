use std::path::Path;

use aves::utils::database::connect_database;

use crate::utils::database::open_local_db;

use super::types::{Project, ProjectError, ProjectLocalBinding, ProjectMachineKind, created_at, project_id};
use super::workspace::{checked_out_branch, ensure_agent_repository};

const ENSURE_AGENT_PROJECT_SQL: &str = include_str!("queries/ensure_agent_project.sql");
const GET_AGENT_PROJECT_SQL: &str = include_str!("queries/get_agent_project.sql");
const INSERT_COMPARISON_BASE_SQL: &str = include_str!("queries/insert_comparison_base.sql");
const UPSERT_LOCAL_BINDING_SQL: &str = include_str!("queries/upsert_local_binding.sql");

/// Ensures Sonya's local project and returns its durable identity for onboarding.
pub async fn ensure_sonya_project(config_dir: &Path) -> Result<Project, ProjectError> {
    ensure_agent_project(config_dir, "sonya", AgentProjectIdentity::Sonya.stable_name()).await
}

enum AgentProjectIdentity {
    Sonya,
}

impl AgentProjectIdentity {
    const fn stable_name(&self) -> &'static str {
        match self {
            Self::Sonya => "Sonya",
        }
    }
}

pub(crate) async fn ensure_agent_project(
    config_dir: &Path,
    directory_name: &str,
    display_name: &str,
) -> Result<Project, ProjectError> {
    let root = ensure_agent_repository(config_dir, directory_name).await?;
    let path = root.to_str().ok_or(ProjectError::InvalidRootEncoding)?;
    let branch = checked_out_branch(root.clone()).await?;
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection.transaction().await?;
    let mut rows = transaction.query(GET_AGENT_PROJECT_SQL, (path,)).await?;
    let existing = rows.next().await?;
    if existing.is_none() {
        drop(rows);
        let id = project_id();
        transaction
            .execute(ENSURE_AGENT_PROJECT_SQL, (id.as_str(), display_name, created_at()?))
            .await?;
        transaction
            .execute(UPSERT_LOCAL_BINDING_SQL, (id.as_str(), path))
            .await?;
        rows = transaction.query(GET_AGENT_PROJECT_SQL, (path,)).await?;
    }
    let row = match existing {
        Some(row) => row,
        None => rows.next().await?.ok_or(ProjectError::NotFound)?,
    };
    let project = Project {
        id: row.get(0)?,
        name: row.get(1)?,
        local_binding: Some(ProjectLocalBinding {
            root: row.get::<Option<String>>(2)?.map(Into::into),
            logo: row.get::<Option<String>>(5)?.map(Into::into),
        }),
        created_at: row.get(3)?,
        machine_kind: ProjectMachineKind::from_db(&row.get::<String>(4)?)?,
    };
    drop(rows);
    transaction
        .execute(
            INSERT_COMPARISON_BASE_SQL,
            (project.id.as_str(), branch.as_deref(), "at_creation"),
        )
        .await?;
    transaction.commit().await?;
    Ok(project)
}
