use super::actor::{
    Actor, INSERT_COMPARISON_BASE_SQL, REGISTER_KNOWN_PROJECT_SQL, SET_KNOWN_BASE_SQL, UPSERT_LOCAL_BINDING_SQL,
};
use super::messages::{ProjectBroadcast, ProjectResponse};
use super::types::{
    HandedOverProjectRoot, Project, ProjectError, ProjectLocalBinding, ProjectMachineKind, created_at, project_id,
};
use super::workspace::{WorkspaceError, checked_out_branch, git_head};
use super::{CREATE_PROJECT_SQL, GET_PROJECT_SQL, LIST_PROJECTS_SQL, RENAME_PROJECT_SQL, scripts};
use crate::utils::database::open_local_db;
use aves::utils::database::connect_database;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const SET_PROJECT_ARCHIVED: &str = include_str!("queries/set_project_archived.sql");

impl Actor {
    pub(super) async fn set_project_archived(
        &self,
        project_id: String,
        archived: bool,
    ) -> Result<ProjectResponse, ProjectError> {
        let db = open_local_db(&self.config_dir).await?;
        let changed = connect_database(&db)
            .await?
            .execute(SET_PROJECT_ARCHIVED, (project_id.as_str(), i64::from(archived)))
            .await?;
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        if changed == 0 {
            return Err(ProjectError::ArchiveUnavailable);
        }
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectChanged { project_id })
            .await;
        Ok(ProjectResponse::ProjectBindingChanged { project })
    }
    pub(super) async fn read_current_scripts(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let scripts = scripts::read_resolved_scripts(&self.config_dir, &project_id).await?;
        Ok(ProjectResponse::CurrentScriptsRead { scripts })
    }

    pub(super) async fn create_project(&mut self, path: &Path) -> Result<ProjectResponse, ProjectError> {
        let (root, name) = HandedOverProjectRoot::validate(path)?;
        let root_path = root
            .path()
            .to_str()
            .ok_or(ProjectError::InvalidRootEncoding)?
            .to_owned();
        let project = Project {
            id: project_id(),
            name,
            local_binding: Some(ProjectLocalBinding {
                root: Some(PathBuf::from(&root_path)),
                logo: None,
            }),
            created_at: created_at()?,
            machine_kind: ProjectMachineKind::UserRepository,
            build_log_dir: None,
            archived: false,
        };
        let branch = checked_out_branch(project.local_root()?.to_path_buf()).await?;
        let root_for_head = project.local_root()?.to_path_buf();
        let head = tokio::task::spawn_blocking(move || git_head(&root_for_head))
            .await
            .map_err(WorkspaceError::JobRecordWorker)?;
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        transaction
            .execute(
                CREATE_PROJECT_SQL,
                (project.id.as_str(), project.name.as_str(), project.created_at),
            )
            .await?;
        transaction
            .execute(UPSERT_LOCAL_BINDING_SQL, (project.id.as_str(), root_path.as_str()))
            .await?;
        transaction
            .execute(SET_KNOWN_BASE_SQL, (project.id.as_str(), head.as_deref()))
            .await?;
        transaction
            .execute(
                INSERT_COMPARISON_BASE_SQL,
                (project.id.as_str(), branch.as_deref(), "at_creation"),
            )
            .await?;
        transaction.commit().await?;
        self.register_project_vault_best_effort(&project.id).await;
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectCreated {
                project_id: project.id.clone(),
            })
            .await;
        Ok(ProjectResponse::ProjectCreated { project })
    }

    pub(super) async fn rename_project(
        &mut self,
        project_id: String,
        name: String,
    ) -> Result<ProjectResponse, ProjectError> {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return Err(ProjectError::NameRequired);
        }
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(RENAME_PROJECT_SQL, (name.as_str(), project_id.as_str()))
            .await?;
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectRenamed {
                project_id,
                name: project.name.clone(),
            })
            .await;
        Ok(ProjectResponse::ProjectRenamed { project })
    }

    pub(super) async fn register_known_project(
        &self,
        project_id: String,
        name: String,
        machine_kind: ProjectMachineKind,
        comparison_base: Option<String>,
    ) -> Result<ProjectResponse, ProjectError> {
        if project_id.trim().is_empty() || name.trim().is_empty() {
            return Err(ProjectError::NameRequired);
        }
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let kind = match machine_kind {
            ProjectMachineKind::UserRepository => "user_repository",
            ProjectMachineKind::YachAgent => "yach_agent",
        };
        transaction
            .execute(
                REGISTER_KNOWN_PROJECT_SQL,
                (project_id.as_str(), name.trim(), created_at()?, kind),
            )
            .await?;
        transaction
            .execute(
                INSERT_COMPARISON_BASE_SQL,
                (project_id.as_str(), comparison_base.as_deref(), "at_creation"),
            )
            .await?;
        transaction.commit().await?;
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectCreated { project_id })
            .await;
        Ok(ProjectResponse::KnownProjectRegistered { project })
    }

    pub(super) async fn list_projects(&self) -> Result<ProjectResponse, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_PROJECTS_SQL, ()).await?;
        let mut projects = Vec::new();
        while let Some(row) = rows.next().await? {
            projects.push(Project {
                id: row.get(0)?,
                name: row.get(1)?,
                local_binding: match row.get::<Option<String>>(5)? {
                    Some(_) => Some(ProjectLocalBinding {
                        root: row.get::<Option<String>>(2)?.map(PathBuf::from),
                        logo: row.get::<Option<Vec<u8>>>(6)?.map(Arc::from),
                    }),
                    None => None,
                },
                created_at: row.get(3)?,
                machine_kind: ProjectMachineKind::from_db(&row.get::<String>(4)?)?,
                build_log_dir: row.get(7)?,
                archived: row.get::<i64>(8)? != 0,
            });
        }
        Ok(ProjectResponse::ProjectsListed { projects })
    }

    pub(super) async fn get_project(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        Ok(ProjectResponse::ProjectFound { project })
    }

    pub(super) fn validate_project_root(&self, path: &Path) -> Result<ProjectResponse, ProjectError> {
        let (root, name) = HandedOverProjectRoot::validate(path)?;
        let root_path = root
            .path()
            .to_str()
            .ok_or(ProjectError::InvalidRootEncoding)?
            .to_owned();
        Ok(ProjectResponse::ProjectRootValidated { name, root_path })
    }

    pub(super) async fn load_project(&self, project_id: &str) -> Result<Option<Project>, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(GET_PROJECT_SQL, (project_id,)).await?;
        let Some(row) = rows.next().await? else {
            return Ok(None);
        };
        Ok(Some(Project {
            id: row.get(0)?,
            name: row.get(1)?,
            local_binding: match row.get::<Option<String>>(5)? {
                Some(_) => Some(ProjectLocalBinding {
                    root: row.get::<Option<String>>(2)?.map(PathBuf::from),
                    logo: row.get::<Option<Vec<u8>>>(6)?.map(Arc::from),
                }),
                None => None,
            },
            created_at: row.get(3)?,
            machine_kind: ProjectMachineKind::from_db(&row.get::<String>(4)?)?,
            build_log_dir: row.get(7)?,
            archived: row.get::<i64>(8)? != 0,
        }))
    }
}
