use std::path::{Path, PathBuf};

use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use chrono::Utc;
use kea::{
    CreateKnowledgeInput, KnowledgeContentType, KnowledgeError, UpdateKnowledgeInput, VaultCreateKnowledgeRequest,
    VaultUpdateKnowledgeRequest, dispatch_create_knowledge, dispatch_update_knowledge,
};
use thiserror::Error;

use super::actor::DocumentsActor;
use super::types::{DocumentId, DocumentsError};
use crate::labels::documents as labels;
use crate::project::{GetProjectVaultInput, ProjectError, dispatch_get_project_vault};
use crate::ticket::TicketId;
use crate::utils::database::open_local_db;

const LOCATION: &str = include_str!("queries/project_docs_location.sql");
const SUCCESS: &str = include_str!("queries/project_docs_success.sql");
const FAILURE: &str = include_str!("queries/project_docs_failure.sql");

/// Failure to resolve a project vault or write its knowledge.
#[derive(Debug, Error)]
pub enum ProjectDocsError {
    /// Project vault lookup failed.
    #[error("{0}")]
    Project(#[from] ProjectError),
    /// Knowledge storage failed.
    #[error("{0}")]
    Knowledge(#[from] KnowledgeError),
}

pub(super) struct ProjectDocumentWrite<'a> {
    pub(super) ticket: &'a TicketId,
    pub(super) id: DocumentId,
    pub(super) version: i64,
    pub(super) kind: String,
    pub(super) title: String,
    pub(super) content: String,
    pub(super) content_type: KnowledgeContentType,
}

/// Narrow boundary for project-vault operations.
#[async_trait::async_trait]
pub(super) trait ProjectDocsWriter: Send + Sync {
    async fn vault_root(&self, project: &str) -> Result<(String, PathBuf), ProjectDocsError>;
    async fn create(&self, vault: String, request: VaultCreateKnowledgeRequest) -> Result<String, ProjectDocsError>;
    async fn update(&self, vault: String, request: VaultUpdateKnowledgeRequest) -> Result<(), ProjectDocsError>;
}

#[async_trait::async_trait]
impl ProjectDocsWriter for BusRpcContext {
    async fn vault_root(&self, project: &str) -> Result<(String, PathBuf), ProjectDocsError> {
        let result = dispatch_get_project_vault(
            self,
            GetProjectVaultInput {
                project_id: project.to_owned(),
            },
        )
        .await?;
        Ok((result.vault_id, result.root))
    }

    async fn create(&self, vault: String, request: VaultCreateKnowledgeRequest) -> Result<String, ProjectDocsError> {
        Ok(dispatch_create_knowledge(
            self,
            CreateKnowledgeInput {
                vault: Some(vault),
                request,
            },
        )
        .await?
        .knowledge
        .backend_id)
    }

    async fn update(&self, vault: String, request: VaultUpdateKnowledgeRequest) -> Result<(), ProjectDocsError> {
        dispatch_update_knowledge(
            self,
            UpdateKnowledgeInput {
                vault: Some(vault),
                request,
            },
        )
        .await?;
        Ok(())
    }
}

fn ensure_root(root: &Path) -> Result<(), ProjectDocsError> {
    let mut current = PathBuf::new();
    for component in root.components() {
        current.push(component.as_os_str());
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(KnowledgeError::Io {
                    path: current.display().to_string(),
                    message: labels::PROJECT_ROOT_SYMLINK.into(),
                }
                .into());
            }
            Ok(_) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(KnowledgeError::from(error).into()),
        }
    }
    std::fs::create_dir_all(root).map_err(KnowledgeError::from)?;
    Ok(())
}

impl DocumentsActor {
    pub(super) async fn project_docs_after_write(
        &self,
        document: ProjectDocumentWrite<'_>,
        first: bool,
    ) -> Result<(), DocumentsError> {
        let ProjectDocumentWrite {
            ticket,
            id,
            version,
            kind,
            title,
            content,
            content_type,
        } = document;
        let db = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&db).await?;
        let id_string = id.0.to_string();
        let mut rows = connection.query(LOCATION, (id_string.as_str(),)).await?;
        let row = rows.next().await?.ok_or(DocumentsError::DocumentNotFound)?;
        let project: String = row.get(0)?;
        let backend: Option<String> = row.get(1)?;
        drop(rows);
        let result = async {
            let writer = self
                .project_docs
                .as_ref()
                .ok_or(KnowledgeError::ChannelRecv)?;
            let (vault, root) = writer.vault_root(&project).await?;
            if first {
                ensure_root(&root)?;
                let path = [
                    "tickets/",
                    ticket.0.as_str(),
                    "/",
                    kind.as_str(),
                    "-",
                    id_string.as_str(),
                    ".md",
                ]
                .concat();
                writer
                    .create(
                        vault,
                        VaultCreateKnowledgeRequest {
                            backend_id: Some(path),
                            title,
                            content: Some(content),
                            input_file: None,
                            content_type,
                            frontmatter: Default::default(),
                            tags: Vec::new(),
                        },
                    )
                    .await
            } else {
                let backend = backend.ok_or_else(|| KnowledgeError::KnowledgeNotFound {
                    backend: "vault".into(),
                    identifier: id_string.clone(),
                })?;
                writer
                    .update(
                        vault,
                        VaultUpdateKnowledgeRequest {
                            backend_id: backend.clone(),
                            path: None,
                            title: None,
                            content: Some(content),
                            content_type: None,
                            frontmatter: None,
                            tags: None,
                        },
                    )
                    .await?;
                Ok(backend)
            }
        }
        .await;
        let now = Utc::now().timestamp_millis();
        match result {
            Ok(backend) => {
                connection
                    .execute(SUCCESS, (backend.as_str(), version, now, id_string.as_str()))
                    .await?;
                Ok(())
            }
            Err(source) => {
                connection
                    .execute(FAILURE, (source.to_string(), now, id_string.as_str()))
                    .await?;
                Err(DocumentsError::ProjectWriteFailed { version, source })
            }
        }
    }
}
