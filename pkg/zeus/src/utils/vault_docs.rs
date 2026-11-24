use std::path::{Path, PathBuf};

use aves::bus::BusRpcContext;
use hades::project::{
    DocInspection, GetProjectVaultInput, InspectProjectDocInput, ProjectVaultSelection, dispatch_get_project_vault,
    dispatch_inspect_project_doc,
};
use kea::{
    GetKnowledgeInput, KnowledgeError, ListKnowledgeTreeInput, SearchKnowledgeInput, SearchMode, VaultKnowledge,
    VaultKnowledgeFilters, VaultKnowledgeTreeEntry, VaultKnowledgeTreeEntryKind, VaultSearchKnowledgeRequest,
    dispatch_get_knowledge, dispatch_list_knowledge_tree, dispatch_search_knowledge,
};

use crate::components::DocsLoad;

fn knowledge_failure<T>(error: &KnowledgeError) -> DocsLoad<T> {
    if matches!(
        error,
        KnowledgeError::VaultNotRegistered { .. } | KnowledgeError::VaultUnavailable { .. }
    ) {
        DocsLoad::Unavailable
    } else {
        DocsLoad::Failed
    }
}

pub(crate) async fn load_vault_tree(
    requests: &BusRpcContext,
    project: String,
    vault: ProjectVaultSelection,
) -> Result<(Vec<VaultKnowledgeTreeEntry>, Option<PathBuf>), DocsLoad<Vec<VaultKnowledgeTreeEntry>>> {
    let root = if vault == ProjectVaultSelection::Project {
        match dispatch_get_project_vault(
            requests,
            GetProjectVaultInput {
                project_id: project.clone(),
            },
        )
        .await
        {
            Ok(registration) if registration.exists => Some(registration.root),
            Ok(_) => return Err(DocsLoad::Unavailable),
            Err(_) => return Err(DocsLoad::Failed),
        }
    } else {
        None
    };
    let output = dispatch_list_knowledge_tree(
        requests,
        ListKnowledgeTreeInput {
            vault: (vault == ProjectVaultSelection::Project).then_some(project),
        },
    )
    .await
    .map_err(|error| knowledge_failure(&error))?;
    Ok((output.entries, root))
}

pub(crate) async fn read_vault_document(
    requests: &BusRpcContext,
    project: String,
    vault: ProjectVaultSelection,
    vault_root: Option<PathBuf>,
    project_root: Option<PathBuf>,
    path: String,
) -> (DocsLoad<VaultKnowledge>, DocsLoad<DocInspection>) {
    let inspect_path = match (vault, vault_root.as_deref(), project_root.as_deref()) {
        (ProjectVaultSelection::Project, Some(root), Some(project)) => root
            .strip_prefix(project)
            .ok()
            .map(|relative| relative.join(&path)),
        (ProjectVaultSelection::Personal, _, _) => Some(Path::new(&path).to_path_buf()),
        _ => None,
    };
    let document = dispatch_get_knowledge(
        requests,
        GetKnowledgeInput {
            vault: (vault == ProjectVaultSelection::Project).then(|| project.clone()),
            request: path,
        },
    )
    .await;
    let inspection = if let Some(path) = inspect_path {
        dispatch_inspect_project_doc(
            requests,
            InspectProjectDocInput {
                project_id: project,
                vault,
                path,
            },
        )
        .await
        .ok()
        .map(|output| output.inspection)
    } else {
        None
    };
    (
        match document {
            Ok(output) => DocsLoad::Ready(output.knowledge),
            Err(error) => knowledge_failure(&error),
        },
        inspection.map_or(DocsLoad::Failed, DocsLoad::Ready),
    )
}

pub(crate) async fn search_vault_docs(
    requests: &BusRpcContext,
    project: String,
    vault: ProjectVaultSelection,
    text: String,
    mode: SearchMode,
) -> DocsLoad<Vec<VaultKnowledgeTreeEntry>> {
    let mut filters = VaultKnowledgeFilters::default();
    if mode == SearchMode::FrontMatter {
        let Some((key, value)) = text.split_once('=') else {
            return DocsLoad::Failed;
        };
        let mut map = serde_json::Map::new();
        map.insert(
            key.trim().to_owned(),
            serde_json::Value::String(value.trim().to_owned()),
        );
        filters.frontmatter = Some(map);
    }
    match dispatch_search_knowledge(
        requests,
        SearchKnowledgeInput {
            vault: (vault == ProjectVaultSelection::Project).then_some(project),
            mode,
            request: VaultSearchKnowledgeRequest {
                query: if mode == SearchMode::FrontMatter {
                    String::new()
                } else {
                    text
                },
                filters,
                limit: 100,
            },
        },
    )
    .await
    {
        Ok(output) => DocsLoad::Ready(
            output
                .0
                .results
                .into_iter()
                .map(|result| VaultKnowledgeTreeEntry {
                    backend_id: result.knowledge.backend_id,
                    path: result.knowledge.path,
                    kind: VaultKnowledgeTreeEntryKind::File,
                })
                .collect(),
        ),
        Err(error) => knowledge_failure(&error),
    }
}
