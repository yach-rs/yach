use std::path::Path;

use aves::utils::database::connect_database;

use crate::application_ui::labels::project as labels;
use crate::utils::database::open_local_db;

use super::types::{Project, ProjectError, ProjectMachineKind, created_at, project_id};
use super::workspace::{checked_out_branch, ensure_sonya_repository};

const ENSURE_AGENT_PROJECT_SQL: &str = include_str!("queries/ensure_agent_project.sql");
const GET_AGENT_PROJECT_SQL: &str = include_str!("queries/get_agent_project.sql");
const INSERT_COMPARISON_BASE_SQL: &str = include_str!("queries/insert_comparison_base.sql");

/// Ensures Sonya's local project and returns its durable identity for onboarding.
pub(crate) async fn ensure_sonya_project(config_dir: &Path) -> Result<Project, ProjectError> {
    let root = ensure_sonya_repository(config_dir).await?;
    let path = root.to_str().ok_or(ProjectError::InvalidRootEncoding)?;
    let branch = checked_out_branch(root.clone()).await?;
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection.transaction().await?;
    transaction
        .execute(
            ENSURE_AGENT_PROJECT_SQL,
            (project_id(), labels::SONYA_PROJECT_NAME, path, created_at()?),
        )
        .await?;
    let mut rows = transaction.query(GET_AGENT_PROJECT_SQL, (path,)).await?;
    let row = rows.next().await?.ok_or(ProjectError::NotFound)?;
    let project = Project {
        id: row.get(0)?,
        name: row.get(1)?,
        root_path: row.get(2)?,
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
