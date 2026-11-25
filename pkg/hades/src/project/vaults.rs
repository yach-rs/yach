use std::path::{Component, Path, PathBuf};

use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use kea::{
    KnowledgeError, RegisterVaultInput, UnregisterVaultInput, dispatch_register_vault, dispatch_unregister_vault,
};

use super::actor::Actor;
use super::messages::ProjectResponse;
use super::types::{ProjectError, ProjectMachineKind};
use crate::utils::database::open_local_db;

const GET_VAULT: &str = include_str!("queries/project_vault.sql");
const SET_VAULT: &str = include_str!("queries/set_project_vault.sql");
const LIST_BOUND: &str = include_str!("queries/list_bound_vaults.sql");

/// Maintains registrations after Project validates their roots.
#[async_trait::async_trait]
pub(super) trait VaultRegistry: Send + Sync {
    async fn register(&self, input: RegisterVaultInput) -> Result<(), KnowledgeError>;
    async fn unregister(&self, input: UnregisterVaultInput) -> Result<(), KnowledgeError>;
}

#[async_trait::async_trait]
impl VaultRegistry for BusRpcContext {
    async fn register(&self, input: RegisterVaultInput) -> Result<(), KnowledgeError> {
        dispatch_register_vault(self, input).await?;
        Ok(())
    }

    async fn unregister(&self, input: UnregisterVaultInput) -> Result<(), KnowledgeError> {
        dispatch_unregister_vault(self, input).await?;
        Ok(())
    }
}

/// Resolve existing components, rejecting traversal and symlink escapes even for missing leaves.
pub(super) fn resolve_root(project: &Path, configured: Option<&Path>) -> Result<PathBuf, ProjectError> {
    let project = std::fs::canonicalize(project).map_err(|_| ProjectError::InvalidVaultRoot)?;
    let candidate = configured.map_or_else(
        || project.join("docs"),
        |path| {
            if path.is_absolute() {
                path.to_path_buf()
            } else {
                project.join(path)
            }
        },
    );
    if candidate
        .components()
        .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(ProjectError::InvalidVaultRoot);
    }
    let relative = candidate
        .strip_prefix(&project)
        .map_err(|_| ProjectError::InvalidVaultRoot)?;
    let mut resolved = project.clone();
    let mut missing = false;
    for component in relative.components() {
        match component {
            Component::Normal(name) => resolved.push(name),
            Component::CurDir => continue,
            _ => return Err(ProjectError::InvalidVaultRoot),
        }
        if !missing {
            match std::fs::symlink_metadata(&resolved) {
                Ok(_) => {
                    resolved = std::fs::canonicalize(&resolved).map_err(|_| ProjectError::InvalidVaultRoot)?;
                    if !resolved.starts_with(&project) {
                        return Err(ProjectError::InvalidVaultRoot);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => missing = true,
                Err(_) => return Err(ProjectError::InvalidVaultRoot),
            }
        }
    }
    Ok(resolved)
}

impl Actor {
    pub(super) async fn vault_root(&self, project_id: &str) -> Result<PathBuf, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(GET_VAULT, (project_id,)).await?;
        let row = rows.next().await?.ok_or(ProjectError::NotFound)?;
        let root: Option<String> = row.get(0)?;
        let configured: Option<String> = row.get(1)?;
        if row.get::<String>(2)? == "yach_agent" {
            return Err(ProjectError::AgentProjectHasNoVault);
        }
        let root = root.ok_or(ProjectError::LocalRootMissing)?;
        resolve_root(Path::new(&root), configured.as_deref().map(Path::new))
    }

    pub(super) async fn get_project_vault(&self, project_id: &str) -> Result<ProjectResponse, ProjectError> {
        let root = self.vault_root(project_id).await?;
        let exists = root.exists();
        Ok(ProjectResponse::ProjectVaultFound {
            vault_id: project_id.to_owned(),
            root,
            exists,
        })
    }

    pub(super) async fn set_project_vault_root(
        &self,
        project_id: &str,
        root: Option<PathBuf>,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        if project.machine_kind == ProjectMachineKind::YachAgent {
            return Err(ProjectError::AgentProjectHasNoVault);
        }
        resolve_root(project.local_root()?, root.as_deref())?;
        let root = root
            .as_deref()
            .map(|path| path.to_str().ok_or(ProjectError::InvalidRootEncoding))
            .transpose()?;
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(SET_VAULT, (project_id, root))
            .await?;
        self.register_project_vault_best_effort(project_id).await;
        Ok(ProjectResponse::ProjectVaultRootSet)
    }

    pub(super) async fn register_project_vault_best_effort(&self, project_id: &str) {
        let root = match self.vault_root(project_id).await {
            Ok(root) => root,
            Err(ProjectError::AgentProjectHasNoVault) => return,
            Err(error) => {
                tracing::warn!(%project_id, %error, "project vault registration deferred");
                return;
            }
        };
        if let Err(error) = self
            .vault_registry
            .register(RegisterVaultInput {
                vault_id: project_id.to_owned(),
                root,
            })
            .await
        {
            tracing::warn!(%project_id, %error, "project vault registration failed");
        }
    }

    pub(super) async fn reconcile_project_vaults(&self) {
        let result = async {
            let database = open_local_db(&self.config_dir).await?;
            let connection = connect_database(&database).await?;
            let mut rows = connection.query(LIST_BOUND, ()).await?;
            let mut ids = Vec::new();
            while let Some(row) = rows.next().await? {
                ids.push(row.get::<String>(0)?);
            }
            Ok::<_, ProjectError>(ids)
        }
        .await;
        match result {
            Ok(ids) => {
                for id in ids {
                    self.register_project_vault_best_effort(&id).await;
                }
            }
            Err(error) => tracing::warn!(%error, "project vault startup reconciliation failed"),
        }
    }

    pub(super) async fn unregister_project_vault(&self, project_id: &str) {
        let root = self.vault_root(project_id).await;
        if let Err(error) = self
            .vault_registry
            .unregister(UnregisterVaultInput {
                vault_id: project_id.to_owned(),
            })
            .await
        {
            tracing::warn!(%project_id, %error, "project vault unregister failed");
        }
        if let Ok(root) = root {
            let hash = turbovault_core::compute_hash(&root.to_string_lossy());
            let index = self.config_dir.join("vault-search").join(&hash[..16]);
            if let Err(error) = std::fs::remove_dir_all(index)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(%project_id, %error, "project vault index cleanup failed");
            }
        }
    }
}
