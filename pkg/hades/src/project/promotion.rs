use aves::bus::BusRpcContext;
use kea::{
    CreateKnowledgeInput, CreateKnowledgeRequest, GetKnowledgeInput, VaultKnowledge, dispatch_create_knowledge,
    dispatch_get_knowledge,
};

use super::doc_inspector::ProjectVaultSelection;
use super::types::ProjectError;

/// The two Kea operations needed to copy a note without deleting its source.
#[async_trait::async_trait]
pub(super) trait PromotionVaults: Send + Sync {
    async fn get(
        &self,
        project: &str,
        vault: ProjectVaultSelection,
        path: String,
    ) -> Result<VaultKnowledge, ProjectError>;
    async fn create(
        &self,
        project: &str,
        vault: ProjectVaultSelection,
        request: CreateKnowledgeRequest,
    ) -> Result<String, ProjectError>;
}

#[async_trait::async_trait]
impl PromotionVaults for BusRpcContext {
    async fn get(
        &self,
        project: &str,
        vault: ProjectVaultSelection,
        path: String,
    ) -> Result<VaultKnowledge, ProjectError> {
        Ok(dispatch_get_knowledge(
            self,
            GetKnowledgeInput {
                vault: vault.id(project),
                request: path,
            },
        )
        .await?
        .knowledge)
    }

    async fn create(
        &self,
        project: &str,
        vault: ProjectVaultSelection,
        request: CreateKnowledgeRequest,
    ) -> Result<String, ProjectError> {
        let knowledge = dispatch_create_knowledge(
            self,
            CreateKnowledgeInput {
                request,
                vault: vault.id(project),
            },
        )
        .await?
        .knowledge;
        Ok(knowledge.path)
    }
}

/// Read once and let Kea's create operation choose a collision-free destination.
pub(super) async fn promote(
    vaults: &dyn PromotionVaults,
    project: &str,
    source: ProjectVaultSelection,
    path: String,
    target: ProjectVaultSelection,
) -> Result<String, ProjectError> {
    if source == target {
        return Err(ProjectError::PromotionSameVault);
    }
    let note = vaults.get(project, source, path.clone()).await?;
    vaults
        .create(
            project,
            target,
            CreateKnowledgeRequest {
                backend_id: Some(path),
                title: note.title,
                content: Some(note.content),
                input_file: None,
                content_type: note.content_type,
                frontmatter: note.frontmatter,
                tags: note.tags,
            },
        )
        .await
}
